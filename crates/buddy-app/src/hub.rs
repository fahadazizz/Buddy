//! `buddy run`: keeps Buddy's parts together while it runs. What the person
//! does on the bar, changes to the settings file, and the voice all meet
//! here; tasks go to the [`Desk`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use buddy_core::{Config, StopReason, Supervisor};
use buddy_ui::{Command, Place, Shared, State, Voice};
use buddy_voice::agent::Note;
use buddy_win::{HotkeyThread, secret};
use tokio::sync::mpsc;

use crate::desk::{Desk, Reply};
use crate::{logging, talk, voice};

/// Its name in Windows' list of programs that start by themselves.
const STARTUP: &str = "Buddy";
/// Tasks left over from before are learned from while Buddy idles.
const LEARN_FIRST: Duration = Duration::from_secs(90);
const LEARN_EVERY: Duration = Duration::from_secs(20 * 60);

/// What the settings hold for the whole process: how the pointer moves and
/// how long finished tasks are kept.
pub fn in_force(c: &Config) {
    use buddy_core::config::Motion;
    buddy_win::pointer::set_travel(match c.mouse.motion {
        Motion::Natural => Some(c.mouse.speed),
        Motion::Instant => None,
    });
    crate::memory_cmd::KEEP_DAYS.store(c.memory.keep_days, Ordering::SeqCst);
}

/// What the bar shows first.
pub fn first_state(config: &Config) -> State {
    State {
        config: config.clone(),
        keys: stored_keys(),
        starts_with_windows: buddy_win::startup::is_on(STARTUP),
        version: env!("CARGO_PKG_VERSION").into(),
        ..State::default()
    }
}

fn stored_keys() -> Vec<String> {
    voice::Service::ALL
        .iter()
        .map(|s| s.id())
        .filter(|id| matches!(secret::load(id), Ok(Some(_))))
        .map(str::to_owned)
        .collect()
}

/// The conversation by voice.
enum Slot {
    Running(talk::Running),
    /// Not there: off, no key, or it failed.
    Without(Voice),
    /// Ending the old one, starting the new.
    Changing,
}

/// Where the conversation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Quiet,
    Listening,
    Answering,
    Reconnecting,
}

pub struct Hub {
    desk: Arc<Desk>,
    supervisor: Arc<Supervisor>,
    config: Config,
    config_path: PathBuf,
    hotkey: HotkeyThread,
    logging: logging::Logging,
    voice: Slot,
    phase: Phase,
    /// The voice's settings or key changed: it starts again once it is quiet.
    stale: bool,
    notes: mpsc::UnboundedSender<Note>,
    started: mpsc::UnboundedSender<Slot>,
}

impl Hub {
    pub fn new(
        desk: Arc<Desk>,
        supervisor: Arc<Supervisor>,
        config: Config,
        config_path: &Path,
        hotkey: HotkeyThread,
        logging: logging::Logging,
    ) -> (Self, Inbox) {
        let (notes, notes_rx) = mpsc::unbounded_channel();
        let (started, started_rx) = mpsc::unbounded_channel();
        let hub = Self {
            desk,
            supervisor,
            config,
            config_path: config_path.to_owned(),
            hotkey,
            logging,
            voice: Slot::Without(Voice::Off),
            phase: Phase::Quiet,
            stale: true,
            notes,
            started,
        };
        (
            hub,
            Inbox {
                notes: notes_rx,
                started: started_rx,
            },
        )
    }

    fn shared(&self) -> &Shared {
        &self.desk.shared
    }

    /// Runs until the person quits on the bar.
    pub async fn run(
        &mut self,
        inbox: &mut Inbox,
        commands: &mut mpsc::UnboundedReceiver<Command>,
        settings: &mut mpsc::UnboundedReceiver<Config>,
    ) {
        let mut tick = tokio::time::interval(Duration::from_millis(150));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut learn =
            tokio::time::interval_at(tokio::time::Instant::now() + LEARN_FIRST, LEARN_EVERY);
        loop {
            if self.stale && self.quiet() {
                self.restart_voice();
            }
            self.show_voice();
            tokio::select! {
                Some(c) = commands.recv() => {
                    if matches!(c, Command::Quit) {
                        return;
                    }
                    self.obey(c);
                }
                Some(c) = settings.recv() => self.apply(c),
                Some(n) = inbox.notes.recv() => self.heard(&n),
                Some(v) = inbox.started.recv() => {
                    self.voice = v;
                    self.phase = Phase::Quiet;
                }
                _ = learn.tick() => self.desk.catch_up(false),
                _ = tick.tick() => {}
            }
        }
    }

    /// Ends the voice.
    pub async fn quit(&mut self) {
        if let Slot::Running(v) = std::mem::replace(&mut self.voice, Slot::Without(Voice::Off)) {
            v.quit().await;
        }
    }

    // ---- the voice

    /// Whether the voice can be changed without cutting anybody off.
    fn quiet(&self) -> bool {
        match &self.voice {
            Slot::Changing => false,
            Slot::Without(_) => true,
            Slot::Running(v) => {
                !matches!(self.phase, Phase::Listening | Phase::Answering)
                    && v.pending().is_zero()
                    && self.desk.busy().is_none()
            }
        }
    }

    fn restart_voice(&mut self) {
        self.stale = false;
        let old = std::mem::replace(&mut self.voice, Slot::Changing);
        let (voice, desk, supervisor) = (
            self.config.voice.clone(),
            self.desk.clone(),
            self.supervisor.clone(),
        );
        let (notes, started) = (self.notes.clone(), self.started.clone());
        tokio::spawn(async move {
            if let Slot::Running(v) = old {
                v.quit().await;
            }
            let _ = started.send(match start_voice(&voice, &desk, &supervisor, notes) {
                Ok(v) => Slot::Running(v),
                Err(why) => Slot::Without(why),
            });
        });
    }

    fn heard(&mut self, n: &Note) {
        self.phase = match n {
            Note::Listening(_) => Phase::Listening,
            Note::Heard => Phase::Answering,
            Note::Turn(_) | Note::Stopped { .. } => Phase::Quiet,
            Note::Reconnecting { .. } => Phase::Reconnecting,
            Note::Connected { .. } if self.phase == Phase::Reconnecting => Phase::Quiet,
            Note::Lost(why) => {
                self.shared()
                    .notice(false, format!("Can't reach Gemini: {why}"));
                Phase::Quiet
            }
            _ => return,
        };
    }

    fn show_voice(&self) {
        let now = match &self.voice {
            Slot::Without(v) => v.clone(),
            Slot::Changing => Voice::Reconnecting,
            Slot::Running(v) => match self.phase {
                Phase::Listening => Voice::Listening,
                Phase::Reconnecting => Voice::Reconnecting,
                _ if !v.pending().is_zero() => Voice::Speaking,
                Phase::Answering => Voice::Thinking,
                Phase::Quiet => Voice::Ready,
            },
        };
        if self.shared().now().voice != now {
            self.shared().update(|s| s.voice = now);
        }
    }

    // ---- settings

    /// Puts `next` in force. A stop key Windows refuses stays as it was.
    fn apply(&mut self, mut next: Config) {
        if next == self.config {
            return;
        }
        let old = self.config.clone();
        if next.hotkeys.stop != old.hotkeys.stop
            && let Err(e) = self.hotkey.rebind(next.hotkeys.stop)
        {
            tracing::error!("{e}; the stop shortcut stays {}", old.hotkeys.stop);
            self.shared().notice(
                false,
                format!("{e}. The stop key stays {}.", old.hotkeys.stop),
            );
            next.hotkeys.stop = old.hotkeys.stop;
            // Written down as refused, it would keep Buddy from starting.
            if let Err(e) = buddy_core::settings_file::save(&self.config_path, &next) {
                tracing::error!("can't write the settings: {e}");
            }
            self.shared().update(|s| s.refused += 1);
        }
        if next.log.level != old.log.level {
            self.logging.set_level(next.log.level);
        }
        if next.voice != old.voice {
            self.stale = true;
        }
        in_force(&next);
        self.config = next.clone();
        self.shared().update(|s| {
            if s.config.brain != next.brain {
                s.trial = None;
            }
            s.config = next;
        });
        tracing::info!("settings changed");
    }

    fn save(&mut self, c: Config) {
        match buddy_core::settings_file::save(&self.config_path, &c) {
            Ok(()) => self.apply(c),
            Err(e) => {
                tracing::warn!("settings not saved: {e}");
                // The last line says what is wrong; those before, where.
                let why = e.lines().rev().find(|l| !l.trim().is_empty());
                self.shared()
                    .notice(false, format!("Not saved: {}", why.unwrap_or(&e).trim()));
                self.shared().update(|s| s.refused += 1);
            }
        }
    }

    /// A key was stored or removed.
    fn keys_changed(&mut self, service: &str) {
        if service == "gemini" {
            self.stale = true;
        }
        let keys = stored_keys();
        self.shared().update(|s| {
            s.keys = keys;
            s.trial = None;
            s.models.remove(service);
            if service == "gemini" {
                s.models.remove("live");
            }
        });
    }

    // ---- the bar

    fn obey(&mut self, c: Command) {
        match c {
            Command::Ask(goal) => {
                let stop = Arc::default();
                if let Err(e) = self.desk.start(goal, stop, None) {
                    self.shared().notice(false, format!("Not now: {e}."));
                }
            }
            Command::Stop => {
                self.supervisor.stop(StopReason::Bar);
            }
            Command::Undo => self.desk.undo(),
            Command::Answer(id, yes) => {
                self.desk
                    .answer(id, if yes { Reply::Yes } else { Reply::No });
            }
            Command::Always(id) => self.desk.answer(id, Reply::Always),
            Command::Say(id, words) => self.desk.answer(id, Reply::Said(words)),
            Command::Save(c) => self.save(*c),
            Command::SetKey(service, key) => match secret::store(&service, &key) {
                Ok(()) => {
                    self.keys_changed(&service);
                    self.shared().notice(true, "Key stored.");
                }
                Err(e) => self.shared().notice(false, format!("Key not stored: {e}")),
            },
            Command::RemoveKey(service) => match secret::delete(&service) {
                Ok(_) => {
                    self.keys_changed(&service);
                    self.shared().notice(true, "Key removed.");
                }
                Err(e) => self.shared().notice(false, format!("Key not removed: {e}")),
            },
            Command::ListModels(list) => {
                let shared = self.shared().clone();
                let url = self.config.brain.custom_url.clone();
                tokio::spawn(async move {
                    match crate::desk::models(&list, &url).await {
                        Ok(m) => shared.update(|s| {
                            s.models.insert(list, m);
                        }),
                        // The name can still be typed by hand.
                        Err(e) => shared.notice(false, format!("Can't list the models: {e}")),
                    }
                });
            }
            Command::TryBrain => self.desk.try_brain(),
            Command::TryMouse => self.show_mouse(),
            Command::LoadMemories => self.desk.with_memory(|_| Ok(None)),
            Command::Remember(text) => self.desk.with_memory(move |m| {
                m.add_fact(buddy_memory::NewFact {
                    about: buddy_memory::Subject::Person,
                    text,
                    source: buddy_memory::Source::Person,
                    // Only goes to the AI with a task it matters to.
                    private: true,
                    doesnt_work: false,
                })
                .map(|_| Some("Remembered.".into()))
                .map_err(|e| e.to_string())
            }),
            Command::Forget(id) => self
                .desk
                .with_memory(move |m| m.forget(&id).map(|()| None).map_err(|e| e.to_string())),
            Command::ForgetEverything => self.desk.with_memory(|m| {
                m.forget_everything()
                    .map(|()| Some("Everything forgotten.".into()))
                    .map_err(|e| e.to_string())
            }),
            Command::Learn => self.desk.catch_up(true),
            Command::Open(p) => self.open(&p),
            Command::StartWithWindows(on) => self.start_with_windows(on),
            Command::Quit => {}
        }
    }

    fn open(&self, p: &Place) {
        let target = match p {
            Place::Page(url) => (*url).to_owned(),
            Place::SettingsFile => {
                if !self.config_path.exists()
                    && let Err(e) = buddy_core::settings_file::save(&self.config_path, &self.config)
                {
                    return self.shared().notice(false, e);
                }
                self.config_path.display().to_string()
            }
            Place::DataFolder => match self.desk.usage.parent() {
                Some(p) => p.display().to_string(),
                None => return,
            },
        };
        let shared = self.shared().clone();
        // Windows may take a moment to open it.
        let _ = std::thread::Builder::new()
            .name("buddy-open".into())
            .spawn(move || {
                if let Err(e) = buddy_win::apps::shell_open(&target) {
                    shared.notice(false, e);
                }
            });
    }

    fn start_with_windows(&self, on: bool) {
        // The launcher beside this program starts it without a console.
        let command = std::env::current_exe()
            .map_err(|e| e.to_string())
            .map(|p| p.with_file_name("buddyw.exe"))
            .and_then(|p| {
                if p.exists() {
                    Ok(format!("\"{}\"", p.display()))
                } else {
                    Err(format!("{} is missing", p.display()))
                }
            });
        let r = match (on, command) {
            (true, Err(e)) => Err(e),
            (true, Ok(c)) => buddy_win::startup::set(STARTUP, Some(&c)),
            (false, _) => buddy_win::startup::set(STARTUP, None),
        };
        if let Err(e) = r {
            self.shared().notice(false, e);
        }
        let now = buddy_win::startup::is_on(STARTUP);
        self.shared().update(|s| s.starts_with_windows = now);
    }

    /// Moves the pointer around a little and back, as it will in tasks.
    fn show_mouse(&self) {
        if self.desk.busy().is_some() || self.shared().now().trying_mouse {
            return;
        }
        let shared = self.shared().clone();
        shared.update(|s| s.trying_mouse = true);
        let _ = std::thread::Builder::new()
            .name("buddy-show-mouse".into())
            .spawn(move || {
                let halt = buddy_win::halt::Mark::now();
                let home = buddy_win::pointer::position();
                for (x, y) in [(-420, 160), (-120, 330), (180, 90), (0, 0)] {
                    let to = buddy_core::Point {
                        x: home.x + x,
                        y: home.y + y,
                    };
                    // The person taking the mouse, or a stop, ends it.
                    if buddy_win::pointer::travel(to, halt).is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                shared.update(|s| s.trying_mouse = false);
            });
    }
}

/// What reaches the hub from Buddy's own parts.
pub struct Inbox {
    notes: mpsc::UnboundedReceiver<Note>,
    started: mpsc::UnboundedReceiver<Slot>,
}

/// Buddy's voice, or why it runs without one.
fn start_voice(
    settings: &buddy_core::config::Voice,
    desk: &Arc<Desk>,
    supervisor: &Arc<Supervisor>,
    notes: mpsc::UnboundedSender<Note>,
) -> Result<talk::Running, Voice> {
    if !settings.enabled {
        tracing::info!("voice is off ([voice] enabled = false); typing and the stop key work");
        return Err(Voice::Off);
    }
    let key = match secret::load("gemini") {
        Ok(Some(k)) => k,
        Ok(None) => {
            tracing::warn!("no voice: no Gemini key is stored; add one in Buddy's settings");
            return Err(Voice::NoKey);
        }
        Err(e) => return Err(Voice::Failed(e.to_string())),
    };
    talk::start(
        settings,
        key.expose(),
        &desk.usage,
        crate::transcripts(settings),
        Some(supervisor.clone()),
        talk::Ears::Real,
        Some(notes),
        Some(desk.clone()),
    )
    .map_err(|e| {
        tracing::error!("no voice: {e}");
        Voice::Failed(e)
    })
}
