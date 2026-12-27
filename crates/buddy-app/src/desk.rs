//! Buddy's one desk: every task runs here, asked for by voice or typed in
//! the bar, one at a time. It keeps what the bar shows up to date, takes the
//! person's answers from either side, and learns from finished tasks while
//! nothing else needs Buddy.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use buddy_task::{Brain, End, Follow, MindLimits, Thought};
use buddy_ui::{Ending, Memo, Memories, Question, Shared, Step, Task, Trial};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::voice_task::{Event, TaskPerson};

/// The person's answer on the bar.
#[derive(Debug)]
pub enum Reply {
    Yes,
    /// Yes, and don't ask again for this very action.
    Always,
    No,
    Said(String),
}

struct Running {
    goal: String,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    question: Option<(u64, oneshot::Sender<Reply>)>,
}

pub struct Desk {
    pub shared: Shared,
    pub usage: PathBuf,
    inner: Mutex<Inner>,
    ids: AtomicU64,
    /// Not before this: learning failed lately.
    learn_after: Mutex<Option<Instant>>,
}

/// Tasks learned from after each one, the newest first: more than one, so
/// those the AI couldn't be reached for catch up.
const LEARN_AFTER_A_TASK: usize = 3;

impl Desk {
    pub fn new(shared: Shared, usage: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            shared,
            usage,
            inner: Mutex::default(),
            ids: AtomicU64::new(1),
            learn_after: Mutex::new(None),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// What Buddy is doing now, if anything.
    pub fn busy(&self) -> Option<String> {
        self.inner().running.as_ref().map(|r| r.goal.clone())
    }

    /// Takes the desk for `goal`. Err: something else is under way.
    fn take(&self, goal: &str, stop: Arc<AtomicBool>) -> Result<(), String> {
        let mut i = self.inner();
        if let Some(r) = &i.running {
            return Err(format!("a task is already running ({})", r.goal));
        }
        i.running = Some(Running {
            goal: goal.to_owned(),
            stop,
        });
        drop(i);
        self.shared.update(|s| {
            s.notice = None;
            s.question = None;
            s.task = Some(Task {
                goal: goal.to_owned(),
                started: Instant::now(),
                plan: Vec::new(),
                at: 0,
                steps: Vec::new(),
                thinking: true,
                checking: false,
                note: None,
                ended: None,
                undo: false,
            });
        });
        Ok(())
    }

    /// The task is over: the desk is free.
    fn end(&self, how: Ending, said: String, undo: bool) {
        {
            let mut i = self.inner();
            i.running = None;
            i.question = None;
        }
        self.shared.update(|s| {
            s.question = None;
            if let Some(t) = &mut s.task {
                t.ended = Some((how, said, Instant::now()));
                t.undo = undo;
                t.thinking = false;
                t.checking = false;
                t.note = None;
            }
        });
    }

    /// Ends the task under way within a step.
    pub fn stop(&self) {
        let mut i = self.inner();
        if let Some(r) = &i.running {
            r.stop.store(true, Ordering::SeqCst);
        }
        i.question = None;
        drop(i);
        self.shared.update(|s| s.question = None);
    }

    // ---- the person's side

    /// Puts a question on the bar.
    pub fn ask(&self, text: &str, yes_or_no: bool) -> (u64, oneshot::Receiver<Reply>) {
        let id = self.ids.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.inner().question = Some((id, tx));
        self.shared.update(|s| {
            s.question = Some(Question {
                id,
                text: text.to_owned(),
                yes_or_no,
            });
        });
        (id, rx)
    }

    /// Question `id` needs no answer any more.
    pub fn settled(&self, id: u64) {
        let mut i = self.inner();
        if i.question.as_ref().is_some_and(|q| q.0 == id) {
            i.question = None;
        }
        drop(i);
        self.shared.update(|s| {
            if s.question.as_ref().is_some_and(|q| q.id == id) {
                s.question = None;
            }
        });
    }

    /// The person answered question `id` on the bar.
    pub fn answer(&self, id: u64, reply: Reply) {
        let q = {
            let mut i = self.inner();
            match &i.question {
                Some((q, _)) if *q == id => i.question.take(),
                _ => None,
            }
        };
        if let Some((_, tx)) = q {
            let _ = tx.send(reply);
        }
        self.settled(id);
    }

    /// What the task is doing, onto the bar.
    pub fn follow(&self, now: Follow<'_>) {
        self.shared.update(|s| {
            let Some(t) = s.task.as_mut().filter(|t| t.ended.is_none()) else {
                return;
            };
            t.note = None;
            match now {
                Follow::Thinking => {
                    t.thinking = true;
                    t.checking = false;
                }
                Follow::Checking => t.checking = true,
                Follow::Plan(p) => t.plan = p.to_vec(),
                Follow::Subgoal(i) => t.at = i,
                Follow::Doing(what) => {
                    t.thinking = false;
                    t.checking = false;
                    t.steps.push(Step {
                        what: what.to_owned(),
                        ok: None,
                    });
                }
                Follow::Did { ok, .. } => {
                    if let Some(l) = t.steps.last_mut() {
                        l.ok = Some(ok);
                    }
                }
            }
        });
    }

    /// Something worth saying meanwhile.
    pub fn note(&self, line: &str) {
        self.shared.update(|s| {
            if let Some(t) = &mut s.task {
                t.note = Some(line.to_owned());
            }
        });
    }

    // ---- tasks

    /// Starts `goal` on a thread of its own (the eyes and hands use COM
    /// there). `voice`: the conversation that asked, told of its questions
    /// and its end. Err: why it can't start now.
    pub fn start(
        self: &Arc<Self>,
        goal: String,
        stop: Arc<AtomicBool>,
        voice: Option<mpsc::UnboundedSender<Event>>,
    ) -> Result<(), String> {
        self.take(&goal, stop.clone())?;
        let desk = self.clone();
        let tell = voice.clone();
        let started = std::thread::Builder::new()
            .name("buddy-task".into())
            .spawn(move || {
                let over = Over(desk.clone());
                // One writer of the memory, from the start until it has
                // learned. Learning under way gives way within a moment.
                let _one_writer = crate::memory_cmd::IN_USE
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                match crate::voice_task::runtime() {
                    Ok(rt) => rt.block_on(desk.clone().run(goal, stop, voice)),
                    Err(e) => desk.cannot(&voice, &e),
                }
                drop(over);
            });
        if let Err(e) = started {
            self.cannot(&tell, &e.to_string());
        }
        Ok(())
    }

    /// The task ends before it began.
    fn cannot(&self, voice: &Option<mpsc::UnboundedSender<Event>>, why: &str) {
        let said = format!("I couldn't start: {why}");
        if let Some(v) = voice {
            let _ = v.send(Event::Ended(json!({"result": "failed", "say": said})));
        }
        self.end(Ending::NotDone, said, false);
    }

    async fn run(
        self: Arc<Self>,
        goal: String,
        stop: Arc<AtomicBool>,
        voice: Option<mpsc::UnboundedSender<Event>>,
    ) {
        // The settings as they are now; a change counts from the next task.
        let cfg = self.shared.now().config.clone();
        let halt = buddy_win::halt::Mark::now();
        let brain = match crate::task::brain_of(&cfg.brain, &self.usage) {
            Ok(b) => b,
            Err(e) => return self.cannot(&voice, &e),
        };
        let mut memory = if cfg.memory.remember {
            crate::memory_cmd::open_default()
                .inspect_err(
                    |e| tracing::warn!(target: "buddy::task", "no memory for this task: {e}"),
                )
                .ok()
        } else {
            None
        };
        let mut world = buddy_task::real::RealWorld::new(
            buddy_see::Eyes::with_privacy(&cfg.privacy.private),
            halt,
            false,
        );
        let person = TaskPerson {
            events: voice.clone(),
            stop: stop.clone(),
            halt,
            desk: Some(self.clone()),
        };
        let stopped = {
            let stop = stop.clone();
            move || stop.load(Ordering::SeqCst) || halt.stopped()
        };
        tracing::info!(target: "buddy::task", goal = %goal, brain = %cfg.brain.spec(), "task started");
        let r = buddy_task::run_mind(
            &goal,
            brain.as_ref(),
            &mut world,
            &person,
            memory.as_mut(),
            MindLimits::default(),
            &stopped,
        )
        .await;
        drop(world);
        tracing::info!(
            target: "buddy::task",
            end = r.end.kind(),
            steps = r.steps.len(),
            tokens_in = r.tokens_in,
            secs = r.elapsed.as_secs_f64(),
            "task ended"
        );
        if let Some(v) = &voice {
            let _ = v.send(Event::Ended(json!({
                "result": r.end.kind(),
                "say": r.spoken(),
                "steps": r.steps.len(),
                "note": match r.end {
                    End::Done { .. } => "Tell the person, in a sentence.",
                    End::Stopped => "The person stopped it: say nothing unless asked.",
                    _ => "Tell the person plainly that it is not done, and why.",
                }
            })));
        }
        let undo = memory
            .as_ref()
            .and_then(|m| m.last_undo().ok())
            .is_some_and(|u| u.as_array().is_some_and(|a| !a.is_empty()));
        self.end(
            match r.end {
                End::Done { .. } => Ending::Done,
                End::Stopped => Ending::Stopped,
                _ => Ending::NotDone,
            },
            r.spoken(),
            undo,
        );
        // After the person has the answer: permissions they gave meanwhile,
        // then learning (§5.2, off the critical path).
        if let Some(m) = memory.as_mut() {
            crate::voice_task::keep_grants(m);
            if cfg.memory.learn {
                self.learn_from(brain.as_ref(), m, LEARN_AFTER_A_TASK).await;
            }
            self.list(m);
        }
    }

    // ---- learning

    /// Learns from up to `max` finished tasks, newest first, giving way at
    /// once when the person wants something. Returns how many it learned from.
    async fn learn_from(
        &self,
        brain: &dyn Brain,
        m: &mut buddy_memory::Memory,
        max: usize,
    ) -> usize {
        let mut learned = 0;
        for _ in 0..max {
            if m.to_distill().is_empty() || self.busy().is_some() {
                break;
            }
            self.shared.update(|s| s.learning = true);
            let l = tokio::select! {
                l = buddy_task::learning::distill(brain, m, 1) => l,
                // Nothing is kept until the answer is there, so letting go
                // here loses nothing: that task is learned from later.
                () = self.wanted() => break,
            };
            tracing::info!(
                target: "buddy::task",
                skills = l.skills_added.len(),
                instances = l.instances.len(),
                refined = l.refined.len(),
                facts = l.facts.len(),
                calls = l.calls,
                dropped = ?l.dropped,
                "learned"
            );
            learned += l.episodes as usize;
            if l.calls > 0 && l.episodes == 0 {
                // The AI can't be reached or has had enough: not now.
                *self.learn_after.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some(Instant::now() + Duration::from_secs(3600));
                break;
            }
        }
        self.shared.update(|s| s.learning = false);
        learned
    }

    /// Resolves when a task wants the desk.
    async fn wanted(&self) {
        while self.busy().is_none() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Learns from tasks left over from before, on a thread of its own, if
    /// nothing else is going on. `asked`: the person clicked for it.
    pub fn catch_up(self: &Arc<Self>, asked: bool) {
        let cfg = self.shared.now().config.clone();
        let later = *self.learn_after.lock().unwrap_or_else(|p| p.into_inner());
        if self.busy().is_some()
            || (!asked
                && (!cfg.memory.remember
                    || !cfg.memory.learn
                    || later.is_some_and(|t| Instant::now() < t)))
        {
            return;
        }
        let desk = self.clone();
        let _ = std::thread::Builder::new()
            .name("buddy-learn".into())
            .spawn(move || {
                let Ok((_guard, mut m)) = crate::voice_task::memory_now() else {
                    return;
                };
                if m.to_distill().is_empty() {
                    return;
                }
                let brain = match crate::task::brain_of(&cfg.brain, &desk.usage) {
                    Ok(b) => b,
                    Err(e) => {
                        if asked {
                            desk.shared.notice(false, e);
                        }
                        return;
                    }
                };
                let Ok(rt) = crate::voice_task::runtime() else {
                    return;
                };
                let max = if asked { 10 } else { LEARN_AFTER_A_TASK };
                let n = rt.block_on(desk.learn_from(brain.as_ref(), &mut m, max));
                desk.list(&m);
                if asked {
                    match n {
                        0 => desk
                            .shared
                            .notice(false, "The AI didn't answer; Buddy tries again later."),
                        1 => desk.shared.notice(true, "Learned from 1 task."),
                        n => desk.shared.notice(true, format!("Learned from {n} tasks.")),
                    }
                }
            });
    }

    // ---- memory

    /// Shows what Buddy remembers in the settings.
    fn list(&self, m: &buddy_memory::Memory) {
        let all = memories(m);
        self.shared.update(|s| s.memories = Some(all));
    }

    /// Changes the memory, if a task isn't using it, and shows it again.
    /// `f` returns what to tell the person.
    pub fn with_memory(
        self: &Arc<Self>,
        f: impl FnOnce(&mut buddy_memory::Memory) -> Result<Option<String>, String> + Send + 'static,
    ) {
        let desk = self.clone();
        let _ = std::thread::Builder::new()
            .name("buddy-memory".into())
            .spawn(move || match crate::voice_task::memory_now() {
                Ok((_guard, mut m)) => {
                    match f(&mut m) {
                        Ok(Some(t)) => desk.shared.notice(true, t),
                        Ok(None) => {}
                        Err(e) => desk.shared.notice(false, e),
                    }
                    desk.list(&m);
                }
                // Learning or a task holds it: what was shown stays.
                Err(e) => desk.shared.update(|s| {
                    let shown = s.memories.get_or_insert_default();
                    if shown.facts.is_empty() && shown.tasks.is_empty() {
                        shown.trouble = Some(first_up(&e));
                    }
                }),
            });
    }

    /// Puts back what the last task changed, as a task of its own.
    pub fn undo(self: &Arc<Self>) {
        let stop = Arc::new(AtomicBool::new(false));
        if let Err(e) = self.take("Put back what the last task changed", stop) {
            return self.shared.notice(false, first_up(&e));
        }
        let desk = self.clone();
        let _ = std::thread::Builder::new()
            .name("buddy-undo".into())
            .spawn(move || {
                let over = Over(desk.clone());
                let private = desk.shared.now().config.privacy.private.clone();
                // Learning gives the memory back within a moment.
                let r = (0..100)
                    .find_map(|_| match crate::voice_task::undo_last(&private) {
                        Err(e) if e.contains("using Buddy's memory") => {
                            std::thread::sleep(Duration::from_millis(100));
                            None
                        }
                        r => Some(r),
                    })
                    .unwrap_or_else(|| Err("Buddy's memory is in use".into()));
                match r {
                    Ok(lines) if lines.is_empty() => {
                        desk.end(Ending::NotDone, "There's nothing to undo.".into(), false);
                    }
                    Ok(lines) => desk.end(Ending::Done, lines.join("\n"), false),
                    Err(e) => desk.end(Ending::NotDone, first_up(&e), true),
                }
                drop(over);
            });
    }

    // ---- the AI

    /// Asks the AI the settings name one short question, as a task would.
    pub fn try_brain(self: &Arc<Self>) {
        self.shared.update(|s| s.trial = Some(Trial::Running));
        let desk = self.clone();
        let _ = std::thread::Builder::new()
            .name("buddy-try".into())
            .spawn(move || {
                let cfg = desk.shared.now().config.brain.clone();
                let mut parts = vec![("Deciding", cfg.decides.clone())];
                if !cfg.checks.is_empty() {
                    parts.push(("Checking", cfg.checks.clone()));
                }
                let two = parts.len() > 1;
                let mut said = Vec::new();
                let mut good = true;
                for (what, spec) in parts {
                    let one = buddy_core::config::Brain {
                        decides: spec,
                        checks: String::new(),
                        custom_url: cfg.custom_url.clone(),
                    };
                    let (ok, line) = match trial(&one, &desk.usage) {
                        Ok(l) => (true, l),
                        Err(e) => (false, e),
                    };
                    good &= ok;
                    said.push(if two {
                        format!("{what}: {line}")
                    } else {
                        first_up(&line)
                    });
                }
                let said = said.join("\n");
                desk.shared.update(|s| {
                    s.trial = Some(if good {
                        Trial::Works(said)
                    } else {
                        Trial::Fails(said)
                    });
                });
            });
    }
}

/// Frees the desk if a task's thread ends without saying how it went (it
/// crashed), so the next task can start.
struct Over(Arc<Desk>);

impl Drop for Over {
    fn drop(&mut self) {
        if std::thread::panicking() && self.0.busy().is_some() {
            self.0.end(
                Ending::NotDone,
                "Something in Buddy broke, so it stopped. The log says what.".into(),
                false,
            );
        }
    }
}

fn trial(brain: &buddy_core::config::Brain, usage: &std::path::Path) -> Result<String, String> {
    let b = crate::task::brain_of(brain, usage)?;
    let rt = crate::voice_task::runtime()?;
    let began = Instant::now();
    let a = rt.block_on(b.think(&Thought {
        system: "You are being tried out. Call the tool you are given.".into(),
        tools: vec![json!({
            "name": "ready",
            "description": "Say that you are ready.",
            "parameters": {"type": "object", "properties": {"word": {"type": "string"}},
                           "required": ["word"]}
        })],
        text: "Call ready with the word \"ready\".".into(),
        image: None,
    }));
    let secs = began.elapsed().as_secs_f64();
    match a {
        Ok(a) if a.call.as_ref().is_some_and(|(n, _)| n == "ready") => {
            Ok(format!("it works; it answered in {secs:.1} s."))
        }
        Ok(_) => {
            Err("it answered, but didn't use the tool it was given, so it can't do tasks.".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The models a service offers, by its name in the settings.
pub async fn models(list: &str, custom_url: &str) -> Result<Vec<String>, String> {
    use buddy_task::brains::Provider;
    let gemini = matches!(list, "live" | "gemini");
    let id = if gemini { "gemini" } else { list };
    let key = buddy_win::secret::load(id).map_err(|e| e.to_string())?;
    let key = key.as_ref().map_or("", |k| k.expose());
    let bearer = format!("Bearer {key}");
    let (url, headers): (String, Vec<(&str, &str)>) = if gemini {
        (
            "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000".into(),
            vec![("x-goog-api-key", key)],
        )
    } else {
        let p = Provider::of(&format!("{list}:x"))
            .ok_or("no such service")?
            .0;
        let url = p.url(custom_url);
        let base = url.strip_suffix("/chat/completions").unwrap_or(&url);
        (
            format!("{base}/models"),
            if key.is_empty() {
                vec![]
            } else {
                vec![("Authorization", bearer.as_str())]
            },
        )
    };
    let a = buddy_win::http::get(&url, &headers, Duration::from_secs(20))
        .await
        .map_err(|e| e.to_string())?;
    if a.status != 200 {
        return Err(format!("the service answered {}", a.status));
    }
    let v: Value = serde_json::from_str(&a.body).map_err(|e| e.to_string())?;
    Ok(model_names(list, &v))
}

/// The names in a service's list of models: what costs nothing first.
fn model_names(list: &str, v: &Value) -> Vec<String> {
    let method = if list == "live" {
        "bidiGenerateContent"
    } else {
        "generateContent"
    };
    let mut names: Vec<String> = match v["models"].as_array() {
        Some(all) => all
            .iter()
            .filter(|m| {
                m["supportedGenerationMethods"]
                    .as_array()
                    .is_none_or(|a| a.iter().any(|x| x == method))
            })
            .filter_map(|m| m["name"].as_str())
            .map(|n| n.trim_start_matches("models/").to_owned())
            .collect(),
        None => v["data"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str().map(str::to_owned))
            .collect(),
    };
    names.sort_by_key(|n| (!n.ends_with(":free"), n.clone()));
    names.dedup();
    names
}

fn first_up(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

/// How long ago `t` was, in words.
fn ago(t: u64) -> String {
    let s = buddy_memory::now().saturating_sub(t);
    let n = |n: u64, what: &str| format!("{n} {what}{} ago", if n == 1 { "" } else { "s" });
    match s {
        0..=59 => "just now".into(),
        60..=3599 => n(s / 60, "minute"),
        3600..=86_399 => n(s / 3600, "hour"),
        _ => n(s / 86_400, "day"),
    }
}

/// The memory as the settings list it.
fn memories(m: &buddy_memory::Memory) -> Memories {
    use buddy_memory::{SkillStatus, Subject};
    let one_line = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    Memories {
        facts: m
            .facts()
            .iter()
            .rev()
            .map(|f| Memo {
                id: f.id.clone(),
                title: one_line(&f.text),
                detail: match &f.about {
                    Subject::Person if f.private => {
                        "About you; sent to the AI only when a task needs it".into()
                    }
                    Subject::Person => "About you".into(),
                    Subject::Program(p) | Subject::Site(p) if f.doesnt_work => {
                        format!("{p}: doesn't work")
                    }
                    Subject::Program(p) | Subject::Site(p) => p.clone(),
                },
            })
            .collect(),
        skills: m
            .skills()
            .iter()
            .rev()
            .filter(|s| s.status != SkillStatus::Retired)
            .map(|s| Memo {
                id: s.id.clone(),
                title: one_line(&s.name),
                detail: format!(
                    "{}{} · worked {} of {} times",
                    if s.programs.is_empty() {
                        String::new()
                    } else {
                        format!("{} · ", s.programs.join(", "))
                    },
                    if s.status == SkillStatus::Proven {
                        "proven"
                    } else {
                        "new"
                    },
                    s.successes.max(1),
                    s.uses.max(1)
                ),
            })
            .collect(),
        permissions: m
            .permissions()
            .iter()
            .rev()
            .map(|p| Memo {
                id: p.id.clone(),
                title: one_line(p.action.as_deref().unwrap_or(&p.covers)),
                detail: format!(
                    "{} · {}",
                    p.class,
                    if p.programs.is_empty() {
                        "any program".into()
                    } else {
                        p.programs.join(", ")
                    }
                ),
            })
            .collect(),
        tasks: m
            .episodes()
            .iter()
            .rev()
            .take(25)
            .map(|e| Memo {
                id: e.id.clone(),
                title: one_line(&e.goal),
                detail: format!(
                    "{} · {}",
                    match e.ending {
                        buddy_memory::Ending::Verified | buddy_memory::Ending::Confirmed => "Done",
                        buddy_memory::Ending::Unconfirmed => "Not confirmed",
                        buddy_memory::Ending::Cannot => "Not done",
                        buddy_memory::Ending::Stopped => "Stopped",
                    },
                    ago(e.at)
                ),
            })
            .collect(),
        to_learn: m.to_distill().len(),
        trouble: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desk() -> Arc<Desk> {
        Desk::new(Shared::default(), "unused.json".into())
    }

    #[test]
    fn one_thing_at_a_time_and_the_bar_follows_it() {
        let d = desk();
        let stop = Arc::new(AtomicBool::new(false));
        d.take("write a note", stop.clone()).unwrap();
        assert!(
            d.take("another", stop.clone())
                .unwrap_err()
                .contains("write a note")
        );
        d.follow(Follow::Plan(&["open it".into(), "write".into()]));
        d.follow(Follow::Subgoal(1));
        d.follow(Follow::Doing("type \"hi\""));
        d.follow(Follow::Did {
            what: "type \"hi\"",
            ok: true,
        });
        let s = d.shared.now();
        let t = s.task.as_ref().unwrap();
        assert_eq!((t.plan.len(), t.at, t.steps[0].ok), (2, 1, Some(true)));
        d.stop();
        assert!(stop.load(Ordering::SeqCst));
        d.end(Ending::Stopped, "Stopped.".into(), false);
        assert!(d.busy().is_none() && d.take("another", stop).is_ok());
    }

    #[test]
    fn an_answer_goes_only_to_the_question_it_was_given_for() {
        let d = desk();
        let (old, mut first) = d.ask("Delete it", true);
        let (new, mut second) = d.ask("Send it", true);
        d.answer(old, Reply::Yes);
        assert!(first.try_recv().is_err(), "the old question is gone");
        assert!(
            second.try_recv().is_err(),
            "and its yes isn't the new one's"
        );
        assert!(d.shared.now().question.is_some());
        d.answer(new, Reply::Yes);
        assert!(matches!(second.try_recv(), Ok(Reply::Yes)));
        assert!(d.shared.now().question.is_none());
    }

    /// What the settings' "Try it" and model list do, for real: one short
    /// request with the stored Gemini key; nothing of the screen is sent.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "real Gemini (free tier): one request"]
    async fn the_ai_in_the_default_settings_answers() {
        let all = models("live", "").await.expect("the list of models");
        let c = buddy_core::Config::default().brain;
        println!("{} live models; settings: {}", all.len(), c.decides);
        assert!(
            all.iter().any(|m| c.decides.ends_with(m.as_str())),
            "{all:?}"
        );
        let usage = std::env::temp_dir().join("buddy-try-usage.json");
        let said = std::thread::spawn(move || trial(&c, &usage))
            .join()
            .unwrap();
        println!("{said:?}");
        assert!(said.is_ok());
    }

    #[test]
    fn model_lists_are_read_free_ones_first() {
        let v = json!({"data": [{"id": "a/b"}, {"id": "z/y:free"}]});
        assert_eq!(model_names("openrouter", &v), ["z/y:free", "a/b"]);
        let v = json!({"models": [
            {"name": "models/one", "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/two-live", "supportedGenerationMethods": ["bidiGenerateContent"]}]});
        assert_eq!(model_names("live", &v), ["two-live"]);
        assert_eq!(model_names("gemini", &v), ["one"]);
    }
}
