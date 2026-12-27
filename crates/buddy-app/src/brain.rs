//! The brain in the running Buddy: the microphone, the speaker and the talk
//! key around it, and what it does as the bar and the transcript show it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use buddy_core::Config;
use buddy_core::config::{Connection, MicProcessing, TalkKey};
use buddy_mind::{Hands, In, Learner, Mind, Out, in_words};
use buddy_ui::{Ending, Question, Shared, Step, Task, Voice};
use buddy_win::audio::{Mic, MicConfig, MicFrame, Processing, Speaker, SpeakerConfig};
use buddy_win::talk::{TalkConfig, TalkEvent, TalkKeyThread};
use serde_json::json;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::transcript::Transcript;

type Line = mpsc::UnboundedSender<In>;

/// The brain as the settings have it, with its notes in `memory`.
pub fn mind(config: &Config, key: &str, memory: &Path) -> Mind {
    let v = &config.voice;
    let mut m = Mind::new(
        &v.model,
        &v.language,
        key,
        Hands::new(&config.privacy.private),
    );
    m.keep_open = match v.connection {
        Connection::Always => None,
        Connection::OnDemand => Some(Duration::from_secs(u64::from(v.keep_open_seconds))),
    };
    match Learner::new(memory.to_owned()) {
        Ok(mut l) => {
            l.remembers = config.memory.remember;
            l.looks_back = config.memory.learn;
            m.learner = Some(l);
        }
        Err(e) => tracing::error!("Buddy can't remember: {}: {e}", memory.display()),
    }
    m
}

/// Where the conversation is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Quiet,
    Listening,
    Thinking,
    Reconnecting,
}

pub struct Brain {
    to: Line,
    phase: Arc<Mutex<Phase>>,
    shared: Shared,
    speaker: Option<Arc<Speaker>>,
    /// Ends the listening when dropped.
    _ears: Option<(Mic, TalkKeyThread)>,
    /// Why nobody can talk with it, if so. It can still be typed to.
    mute: Option<Voice>,
    running: JoinHandle<()>,
    showing: JoinHandle<()>,
}

impl Brain {
    pub fn start(
        config: &Config,
        key: &str,
        shared: Shared,
        memory: &Path,
        transcripts: Option<PathBuf>,
    ) -> Result<Self, String> {
        // Its hands leave the mouse and keyboard to the person.
        buddy_win::presence::start().map_err(|e| e.to_string())?;
        let (to, input) = mpsc::unbounded_channel();
        let (tell, mut out) = mpsc::unbounded_channel();
        let (speaker, ears, mute) = if config.voice.enabled {
            match voice(config, &to, &shared) {
                Ok((s, e)) => (Some(Arc::new(s)), Some(e), None),
                Err(why) => {
                    tracing::error!("no voice: {why}");
                    (None, None, Some(Voice::Failed(why)))
                }
            }
        } else {
            tracing::info!("voice is off; typing and the stop key work");
            (None, None, Some(Voice::Off))
        };
        let running = tokio::spawn(Arc::new(mind(config, key, memory)).run(input, tell));
        let phase = Arc::new(Mutex::new(Phase::Quiet));
        let mut show = Show::new(shared.clone());
        let (p, sound) = (phase.clone(), speaker.clone());
        let transcript = transcripts.and_then(|dir| {
            Transcript::start(dir)
                .inspect_err(|e| tracing::error!("no transcript: {e}"))
                .ok()
        });
        let showing = tokio::spawn(async move {
            while let Some(o) = out.recv().await {
                match (&o, &sound) {
                    (Out::Voice(b), Some(s)) => s.play_bytes(b),
                    (Out::Hush, Some(s)) => s.flush(),
                    _ => {}
                }
                if let Some(t) = &transcript {
                    write(t, &o);
                }
                show.take(o);
                *lock(&p) = show.phase;
            }
        });
        Ok(Self {
            to,
            phase,
            shared,
            speaker,
            _ears: ears,
            mute,
            running,
            showing,
        })
    }

    /// What the person typed, or answered on the bar.
    pub fn ask(&self, text: String) {
        let _ = self.to.send(In::Text(text));
    }

    pub fn forget(&self) {
        let _ = self.to.send(In::Forget);
    }

    /// For stopping it from anywhere.
    pub fn line(&self) -> Line {
        self.to.clone()
    }

    fn speaking(&self) -> bool {
        self.speaker
            .as_ref()
            .is_some_and(|s| !s.pending().is_zero())
    }

    /// The conversation, as the bar shows it.
    pub fn voice(&self) -> Voice {
        match *lock(&self.phase) {
            Phase::Listening => Voice::Listening,
            Phase::Reconnecting => Voice::Reconnecting,
            _ if self.speaking() => Voice::Speaking,
            Phase::Thinking => Voice::Thinking,
            Phase::Quiet => self.mute.clone().unwrap_or(Voice::Ready),
        }
    }

    /// Whether it can be ended without cutting anything off.
    pub fn quiet(&self) -> bool {
        *lock(&self.phase) == Phase::Quiet
            && !self.speaking()
            && self
                .shared
                .now()
                .task
                .as_ref()
                .is_none_or(|t| t.ended.is_some())
    }

    pub async fn quit(self) {
        let _ = self.to.send(In::Quit);
        // It may look back once more at what was just done.
        let within = buddy_mind::LAST_LOOK + Duration::from_secs(3);
        let _ = tokio::time::timeout(within, self.running).await;
        let _ = tokio::time::timeout(Duration::from_secs(1), self.showing).await;
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

// ---- hearing

/// The microphone is always open, and what it hears is thrown away, but for
/// the last second: a talk starts at the press, a moment before it is known
/// to be one.
#[derive(Default)]
struct Ears {
    talking: bool,
    /// The loudest sample since the talk began.
    peak: u16,
    last: VecDeque<MicFrame>,
}

/// Frames of 20 ms: a second.
const KEPT: usize = 50;
/// How long before the press counts, and how long after the release: people
/// let go while the last word still sounds.
const BEFORE: Duration = Duration::from_millis(200);
const AFTER: Duration = Duration::from_millis(350);

fn voice(
    config: &Config,
    to: &Line,
    shared: &Shared,
) -> Result<(Speaker, (Mic, TalkKeyThread)), String> {
    let v = &config.voice;
    let speaker =
        Speaker::start(SpeakerConfig::default()).map_err(|e| format!("the speaker: {e}"))?;
    let ears = Arc::new(Mutex::new(Ears::default()));
    let (e, sound) = (ears.clone(), to.clone());
    let cfg = MicConfig {
        processing: match v.mic_processing {
            MicProcessing::Default => Processing::Default,
            MicProcessing::Communications => Processing::Communications,
            MicProcessing::Speech => Processing::Speech,
            MicProcessing::Unprocessed => Processing::Unprocessed,
        },
        ..MicConfig::default()
    };
    let mic = Mic::start(cfg, move |f| {
        let mut e = lock(&e);
        if e.talking {
            let peak = f.pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
            e.peak = e.peak.max(peak);
            let _ = sound.send(In::Sound(f.pcm));
        } else {
            e.last.push_back(f);
            if e.last.len() > KEPT {
                e.last.pop_front();
            }
        }
    })
    .map_err(|e| format!("the microphone: {e}"))?;
    tracing::info!(microphone = %mic.info().device.name, "listening while the talk key is held");
    let key = TalkConfig {
        key: match v.talk_key {
            TalkKey::RightCtrl => buddy_win::talk::TalkKey::RightCtrl,
            TalkKey::RightShift => buddy_win::talk::TalkKey::RightShift,
        },
        hold: Duration::from_millis(u64::from(v.talk_hold_ms)),
        ..TalkConfig::default()
    };
    let (keys, shared) = (to.clone(), shared.clone());
    let talk = TalkKeyThread::start(key, move |event| match event {
        TalkEvent::Start { pressed_at } => {
            // At once, whatever the conversation is busy with.
            buddy_win::halt::raise();
            let from = pressed_at.checked_sub(BEFORE).unwrap_or(pressed_at);
            let mut e = lock(&ears);
            let _ = keys.send(In::Speak);
            for f in std::mem::take(&mut e.last) {
                if f.captured_at >= from {
                    let _ = keys.send(In::Sound(f.pcm));
                }
            }
            (e.talking, e.peak) = (true, 0);
        }
        TalkEvent::End { .. } => {
            let (ears, keys, shared) = (ears.clone(), keys.clone(), shared.clone());
            let _ = std::thread::Builder::new()
                .name("buddy-heard".into())
                .spawn(move || {
                    std::thread::sleep(AFTER);
                    let mut e = lock(&ears);
                    e.talking = false;
                    let _ = keys.send(In::Spoken);
                    tracing::info!(peak = e.peak, "heard the person");
                    if let Some(t) = trouble(e.peak) {
                        shared.notice(false, t);
                    }
                });
        }
        TalkEvent::Cancel => {
            lock(&ears).talking = false;
            let _ = keys.send(In::Spoken);
            let _ = keys.send(In::Stop);
        }
    })
    .map_err(|e| format!("the talk key: {e}"))?;
    Ok((speaker, (mic, talk)))
}

/// What is wrong with a microphone whose loudest sample was `peak`.
fn trouble(peak: u16) -> Option<&'static str> {
    match peak {
        0..=2 => Some("Your microphone gives no sound at all. Is it muted?"),
        3..=600 => Some("Buddy hardly hears you: turn the microphone up."),
        32_700.. => Some("Your microphone is too loud, so words get cut: turn it down a little."),
        _ => None,
    }
}

// ---- showing

/// Keeps the bar's state up to what the brain does.
struct Show {
    shared: Shared,
    phase: Phase,
    /// A new request whose words haven't come yet.
    new: bool,
    /// The person is answering a question: the task goes on.
    answering: bool,
    said: String,
    /// What they said while answering.
    answer: String,
}

static QUESTIONS: AtomicU64 = AtomicU64::new(1);

impl Show {
    fn new(shared: Shared) -> Self {
        Self {
            shared,
            phase: Phase::Quiet,
            new: false,
            answering: false,
            said: String::new(),
            answer: String::new(),
        }
    }

    fn task(&self, f: impl FnOnce(&mut Task)) {
        self.shared.update(|s| {
            if let Some(t) = s.task.as_mut().filter(|t| t.ended.is_none()) {
                f(t);
            }
        });
    }

    fn end(&mut self, how: Ending, text: String) {
        self.task(|t| t.ended = Some((how, text, Instant::now())));
        self.phase = Phase::Quiet;
        self.said.clear();
    }

    /// The person has something to say: an answer, if they were asked.
    fn turn(&mut self) {
        self.answering = self.shared.now().question.is_some();
        self.shared.update(|s| s.question = None);
        if !self.answering {
            self.end(Ending::Stopped, "You said something else.".into());
        }
        self.new = !self.answering;
        self.said.clear();
        self.answer.clear();
    }

    /// The task starts with its first word or deed, whichever comes first.
    fn begin(&mut self, goal: &str) {
        if std::mem::take(&mut self.new) {
            self.shared.update(|s| {
                s.task = Some(Task {
                    goal: goal.trim_start().into(),
                    started: Instant::now(),
                    steps: Vec::new(),
                    ended: None,
                });
            });
        }
    }

    fn take(&mut self, o: Out) {
        match o {
            Out::Listening => {
                self.turn();
                self.phase = Phase::Listening;
            }
            Out::Thinking => self.phase = Phase::Thinking,
            Out::Asked(t) => {
                self.turn();
                self.phase = Phase::Thinking;
                self.begin(&t);
            }
            Out::Heard(t) if self.answering => self.answer.push_str(&t),
            Out::Heard(t) if self.new => self.begin(&t),
            // The words can come after the first deed.
            Out::Heard(t) => self.task(|k| k.goal.push_str(&t)),
            Out::Said(t) => {
                self.begin("");
                self.said.push_str(&t);
            }
            Out::Doing { name, args } => {
                self.begin("");
                // What it said before it acted was on the way, not the end.
                self.said.clear();
                let what = in_words(&name, &args);
                self.task(|t| t.steps.push(Step { what, ok: None }));
            }
            Out::Did { ok, .. } => self.task(|t| {
                if let Some(s) = t.steps.last_mut().filter(|s| s.ok.is_none()) {
                    s.ok = Some(ok);
                }
            }),
            Out::Idle { asking: true } if !self.said.trim().is_empty() => {
                self.phase = Phase::Quiet;
                let text = std::mem::take(&mut self.said).trim().to_owned();
                let id = QUESTIONS.fetch_add(1, Ordering::SeqCst);
                self.shared
                    .update(|s| s.question = Some(Question { id, text }));
            }
            Out::Idle { .. } => {
                let said = match self.said.trim() {
                    "" => "Finished.".to_owned(),
                    t => t.to_owned(),
                };
                self.end(Ending::Finished, said);
            }
            Out::Stopped => {
                self.shared.update(|s| s.question = None);
                self.new = false;
                self.end(Ending::Stopped, "Stopped.".into());
            }
            Out::Reconnecting => self.phase = Phase::Reconnecting,
            Out::Back => self.phase = Phase::Thinking,
            Out::Lost(why) => {
                tracing::warn!("the conversation was lost: {why}");
                self.shared
                    .notice(false, format!("Can't reach Gemini: {why}"));
                self.end(Ending::Stopped, "Not done: the connection was lost.".into());
            }
            Out::Tokens(n) => tracing::debug!(tokens = n, "answered"),
            Out::Voice(_) | Out::Hush => {}
        }
    }
}

/// The transcript's line for `o`, if it is worth one.
fn write(t: &Transcript, o: &Out) {
    let line = match o {
        Out::Asked(x) => json!({"who": "you", "typed": x}),
        Out::Listening => json!({"who": "you", "spoke": true}),
        Out::Heard(x) => json!({"who": "you", "text": x}),
        Out::Said(x) => json!({"who": "buddy", "text": x}),
        Out::Doing { name, args } => json!({"who": "buddy", "does": name, "args": args}),
        Out::Did { ok, result } => json!({"who": "buddy", "ok": ok, "result": result}),
        Out::Idle { asking } => json!({"who": "buddy", "finished": true, "asking": asking}),
        Out::Stopped => json!({"who": "you", "stopped": true}),
        Out::Reconnecting => json!({"who": "link", "text": "reconnecting"}),
        Out::Back => json!({"who": "link", "text": "back"}),
        Out::Lost(why) => json!({"who": "link", "text": why}),
        Out::Thinking | Out::Voice(_) | Out::Hush | Out::Tokens(_) => return,
    };
    t.line(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doing(name: &str, target: &str) -> Out {
        Out::Doing {
            name: name.into(),
            args: json!({"target": target}),
        }
    }

    #[test]
    fn a_spoken_task_its_question_and_its_end() {
        let shared = Shared::default();
        let mut s = Show::new(shared.clone());
        s.take(Out::Listening);
        s.take(Out::Thinking);
        // The deed can come before the words.
        s.take(doing("click", "old notes"));
        s.take(Out::Heard("Delete ".into()));
        s.take(Out::Heard("old notes.".into()));
        s.take(Out::Did {
            ok: true,
            result: String::new(),
        });
        s.take(Out::Said("Shall I delete old notes?".into()));
        s.take(Out::Idle { asking: true });
        let now = shared.now();
        let t = now.task.as_ref().unwrap();
        assert_eq!(t.goal, "Delete old notes.");
        assert_eq!((t.steps.len(), t.steps[0].ok), (1, Some(true)));
        assert!(t.ended.is_none(), "it waits");
        assert_eq!(
            now.question.as_ref().unwrap().text,
            "Shall I delete old notes?"
        );

        // The answer goes on with the same task.
        s.take(Out::Asked("Yes.".into()));
        s.take(doing("click", "delete"));
        s.take(Out::Said("It's deleted.".into()));
        s.take(Out::Idle { asking: false });
        let now = shared.now();
        let t = now.task.as_ref().unwrap();
        assert!(now.question.is_none());
        assert_eq!((t.goal.as_str(), t.steps.len()), ("Delete old notes.", 2));
        let (how, said, _) = t.ended.clone().unwrap();
        assert_eq!((how, said.as_str()), (Ending::Finished, "It's deleted."));
        assert_eq!(s.phase, Phase::Quiet);
    }

    #[test]
    fn something_else_a_stop_and_a_lost_line_end_the_task() {
        let shared = Shared::default();
        let mut s = Show::new(shared.clone());
        let goal = || shared.now().task.as_ref().unwrap().goal.clone();
        let over = || shared.now().task.as_ref().unwrap().ended.is_some();
        s.take(Out::Asked("find Lahore".into()));
        s.take(Out::Listening);
        assert!(over());
        s.take(Out::Thinking);
        s.take(Out::Heard("No, Karachi.".into()));
        assert_eq!((goal().as_str(), over()), ("No, Karachi.", false));
        s.take(Out::Stopped);
        assert!(over());
        s.take(Out::Asked("again".into()));
        s.take(Out::Lost("no internet".into()));
        assert!(over() && shared.now().notice.is_some());
        assert_eq!(s.phase, Phase::Quiet);
    }
}
