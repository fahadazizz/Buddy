//! `buddy run`: keeps Buddy's parts together while it runs. What the person
//! does on the bar, changes to the settings file, and the voice all meet
//! here, around the [`Brain`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use buddy_core::{Config, StopReason, Supervisor};
use buddy_mind::{Note, Notes};
use buddy_ui::{Command, Memo, MemoKind, Place, Shared, State, Voice};
use buddy_win::{HotkeyThread, secret};
use tokio::sync::mpsc;

use crate::brain::Brain;
use crate::{keys, logging};

/// Its name in Windows' list of programs that start by themselves.
const STARTUP: &str = "Buddy";
/// The folder of Buddy's notes, in its own.
const MEMORY: &str = "memory";

/// What the settings hold for the whole process: how the pointer moves.
pub fn in_force(c: &Config) {
    use buddy_core::config::Motion;
    buddy_win::pointer::set_travel(match c.mouse.motion {
        Motion::Natural => Some(c.mouse.speed),
        Motion::Instant => None,
    });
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
    keys::Service::ALL
        .iter()
        .map(|s| s.id())
        .filter(|id| matches!(secret::load(id), Ok(Some(_))))
        .map(str::to_owned)
        .collect()
}

/// The brain, or why there is none.
enum Slot {
    Running(Box<Brain>),
    Without(Voice),
    /// Ending the old one, starting the new.
    Changing,
}

/// Stops what the brain is doing, from any thread.
#[derive(Clone, Default)]
pub struct Stopper(Arc<Mutex<Option<mpsc::UnboundedSender<buddy_mind::In>>>>);

impl Stopper {
    pub fn stop(&self) {
        if let Some(to) = &*self.0.lock().unwrap_or_else(|p| p.into_inner()) {
            let _ = to.send(buddy_mind::In::Stop);
        }
    }

    fn set(&self, b: Option<&Brain>) {
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = b.map(Brain::line);
    }
}

pub struct Hub {
    shared: Shared,
    data: PathBuf,
    /// What Buddy remembers, and the notes as the bar shows them.
    memory: Notes,
    notes: Vec<Note>,
    supervisor: Arc<Supervisor>,
    stopper: Stopper,
    config: Config,
    config_path: PathBuf,
    hotkey: HotkeyThread,
    logging: logging::Logging,
    brain: Slot,
    /// Its settings or key changed: it starts again once it is quiet.
    stale: bool,
    started: mpsc::UnboundedSender<Slot>,
}

impl Hub {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        shared: Shared,
        data: PathBuf,
        supervisor: Arc<Supervisor>,
        stopper: Stopper,
        config: Config,
        config_path: &Path,
        hotkey: HotkeyThread,
        logging: logging::Logging,
    ) -> (Self, Inbox) {
        let (started, inbox) = mpsc::unbounded_channel();
        let hub = Self {
            shared,
            memory: Notes::new(data.join(MEMORY)),
            notes: Vec::new(),
            data,
            supervisor,
            stopper,
            config,
            config_path: config_path.to_owned(),
            hotkey,
            logging,
            brain: Slot::Without(Voice::Off),
            stale: true,
            started,
        };
        (hub, Inbox(inbox))
    }

    fn shared(&self) -> &Shared {
        &self.shared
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
        loop {
            if self.stale && self.quiet() {
                self.restart();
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
                Some(b) = inbox.0.recv() => {
                    self.stopper.set(match &b {
                        Slot::Running(b) => Some(b),
                        _ => None,
                    });
                    self.brain = b;
                }
                _ = tick.tick() => {}
            }
        }
    }

    pub async fn quit(&mut self) {
        if let Slot::Running(b) = std::mem::replace(&mut self.brain, Slot::Changing) {
            b.quit().await;
        }
    }

    // ---- the brain

    /// Whether it can be changed without cutting anything off.
    fn quiet(&self) -> bool {
        match &self.brain {
            Slot::Changing => false,
            Slot::Without(_) => true,
            Slot::Running(b) => b.quiet(),
        }
    }

    fn restart(&mut self) {
        self.stale = false;
        self.stopper.set(None);
        let old = std::mem::replace(&mut self.brain, Slot::Changing);
        let (config, shared) = (self.config.clone(), self.shared.clone());
        let transcripts = config
            .voice
            .transcripts
            .then(|| self.data.join("transcripts"));
        let memory = self.data.join(MEMORY);
        let started = self.started.clone();
        tokio::spawn(async move {
            if let Slot::Running(b) = old {
                b.quit().await;
            }
            let new = match secret::load("gemini") {
                Ok(Some(key)) => Brain::start(&config, key.expose(), shared, &memory, transcripts)
                    .map(|b| Slot::Running(Box::new(b)))
                    .unwrap_or_else(|e| Slot::Without(Voice::Failed(e))),
                Ok(None) => Slot::Without(Voice::NoKey),
                Err(e) => Slot::Without(Voice::Failed(e.to_string())),
            };
            if let Slot::Without(why) = &new {
                tracing::warn!("Buddy can't be asked for anything: {why:?}");
            }
            let _ = started.send(new);
        });
    }

    fn show_voice(&self) {
        let now = match &self.brain {
            Slot::Without(v) => v.clone(),
            Slot::Changing => Voice::Reconnecting,
            Slot::Running(b) => b.voice(),
        };
        if self.shared().now().voice != now {
            self.shared().update(|s| s.voice = now);
        }
    }

    /// Gives the brain what the person typed or clicked.
    fn ask(&self, text: String) {
        match &self.brain {
            Slot::Running(b) => b.ask(text),
            Slot::Without(Voice::NoKey) => self
                .shared()
                .notice(false, "Buddy needs a free Gemini key first (see API keys)."),
            Slot::Without(Voice::Failed(why)) => {
                self.shared().notice(false, format!("Not now: {why}"))
            }
            _ => self
                .shared()
                .notice(false, "Buddy is just starting. Ask again in a moment."),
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
        if next.voice != old.voice || next.privacy != old.privacy || next.memory != old.memory {
            self.stale = true;
        }
        in_force(&next);
        self.config = next.clone();
        self.shared().update(|s| s.config = next);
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
            s.models.clear();
        });
    }

    // ---- the bar

    fn obey(&mut self, c: Command) {
        match c {
            Command::Ask(text) => self.ask(text),
            Command::Stop => {
                self.supervisor.stop(StopReason::Bar);
            }
            Command::Answer(id, yes) => {
                // Not a question that has gone meanwhile.
                if self.shared().now().question.as_ref().map(|q| q.id) == Some(id) {
                    self.ask(if yes { "Yes." } else { "No." }.into());
                }
            }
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
            Command::ListModels => {
                let shared = self.shared().clone();
                tokio::spawn(async move {
                    match keys::live_models().await {
                        Ok(m) => shared.update(|s| s.models = m),
                        // The name can still be typed by hand.
                        Err(e) => shared.notice(false, format!("Can't list the models: {e}")),
                    }
                });
            }
            Command::ReadMemory => self.read_memory(),
            Command::Remember(text) => {
                self.memory.add(&text);
                self.read_memory();
            }
            Command::Forget(m) => {
                let at = self.shared().now().memos.iter().position(|o| *o == m);
                if let Some(n) = at.and_then(|i| self.notes.get(i)) {
                    self.memory.remove(n);
                }
                self.read_memory();
            }
            Command::ForgetEverything => {
                if let Slot::Running(b) = &self.brain {
                    b.forget();
                }
                match self.memory.clear() {
                    Ok(()) => self.shared().notice(true, "All forgotten."),
                    Err(e) => self
                        .shared()
                        .notice(false, format!("Not all forgotten: {e}")),
                }
                self.read_memory();
            }
            Command::TryMouse => self.show_mouse(),
            Command::Open(p) => self.open(&p),
            Command::StartWithWindows(on) => self.start_with_windows(on),
            Command::Quit => {}
        }
    }

    fn read_memory(&mut self) {
        self.notes = self.memory.all();
        let memos = self.notes.iter().map(|n| Memo {
            kind: if n.on_the_person() {
                MemoKind::You
            } else if n.is_past_work() {
                MemoKind::Done
            } else {
                MemoKind::Learned
            },
            text: n.text().to_owned(),
            about: n.page.replace('-', " "),
        });
        let memos = memos.collect();
        self.shared().update(|s| s.memos = memos);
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
            Place::DataFolder => self.data.display().to_string(),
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
        let now = self.shared().now();
        if now.task.as_ref().is_some_and(|t| t.ended.is_none()) || now.trying_mouse {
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

/// The brain, once it has started.
pub struct Inbox(mpsc::UnboundedReceiver<Slot>);
