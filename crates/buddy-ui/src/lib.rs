//! Buddy on screen: the bar at the top, with a box to type a task in, what
//! Buddy is doing, its questions, and the settings. It only shows a
//! [`State`] and sends [`Command`]s; what they do is the app's.
#![forbid(unsafe_code)]

mod bar;
mod logo;
mod settings;
mod theme;
mod ui;

use std::sync::{Arc, Mutex};
use std::time::Instant;

use buddy_core::Config;
use buddy_win::panel::{self, Waker};
use buddy_win::secret::Secret;

pub use bar::BarView;

/// The conversation by voice, as it is now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Voice {
    /// Turned off in the settings.
    #[default]
    Off,
    /// No Gemini key is stored.
    NoKey,
    /// It couldn't start: why.
    Failed(String),
    Ready,
    Listening,
    Thinking,
    Speaking,
    Reconnecting,
}

/// One thing the task did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub what: String,
    /// It went as it was meant to; None: under way.
    pub ok: Option<bool>,
}

/// How a task ended. Whether it went well is Buddy's to say, in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Finished,
    Stopped,
}

/// What the person asked for last, and what came of it.
#[derive(Debug, Clone)]
pub struct Task {
    pub goal: String,
    pub started: Instant,
    pub steps: Vec<Step>,
    /// How it ended, what Buddy says about it, and when.
    pub ended: Option<(Ending, String, Instant)>,
}

/// A question the task waits on: a yes or a no.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: u64,
    pub text: String,
}

/// Something to tell the person, shown for a few seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub good: bool,
    pub at: Instant,
}

/// One thing Buddy remembers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memo {
    pub kind: MemoKind,
    pub text: String,
    /// The kind of work it is about.
    pub about: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoKind {
    /// What the person told it about themselves.
    You,
    /// How something is done.
    Learned,
    /// Past work.
    Done,
}

/// Everything the bar shows.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub config: Config,
    pub voice: Voice,
    pub task: Option<Task>,
    pub question: Option<Question>,
    /// The pointer is being shown off from the settings.
    pub trying_mouse: bool,
    pub notice: Option<Notice>,
    /// Services with a stored key.
    pub keys: Vec<String>,
    /// The models the key can use, once asked for.
    pub models: Vec<String>,
    /// What Buddy remembers, as last read.
    pub memos: Vec<Memo>,
    pub starts_with_windows: bool,
    /// How many changes to the settings were refused: the settings show what
    /// is in force again.
    pub refused: u32,
    pub version: String,
}

/// Something the person did on the bar.
#[derive(Debug)]
pub enum Command {
    /// What the person typed: something to do, or a word on what it is doing.
    Ask(String),
    /// Stop everything Buddy is doing.
    Stop,
    /// The answer to question `id`: a yes or a no the person clicked.
    Answer(u64, bool),
    /// These settings from now on.
    Save(Box<Config>),
    SetKey(String, Secret),
    RemoveKey(String),
    /// Fetch the list of models.
    ListModels,
    /// Read what Buddy remembers.
    ReadMemory,
    /// The person tells Buddy something about themselves.
    Remember(String),
    Forget(Memo),
    ForgetEverything,
    /// Move the pointer a little, to see how it moves.
    TryMouse,
    /// Open a page or a folder.
    Open(Place),
    StartWithWindows(bool),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Page(&'static str),
    SettingsFile,
    DataFolder,
}

/// The state, shared between Buddy and its bar.
#[derive(Debug, Clone, Default)]
pub struct Shared {
    state: Arc<Mutex<Arc<State>>>,
    waker: Waker,
}

impl Shared {
    pub fn new(state: State) -> Self {
        Self {
            state: Arc::new(Mutex::new(Arc::new(state))),
            waker: Waker::default(),
        }
    }

    pub fn now(&self) -> Arc<State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Changes the state; the bar shows it at once.
    pub fn update(&self, f: impl FnOnce(&mut State)) {
        f(Arc::make_mut(
            &mut self.state.lock().unwrap_or_else(|p| p.into_inner()),
        ));
        self.waker.wake();
    }

    pub fn notice(&self, good: bool, text: impl Into<String>) {
        let text = text.into();
        self.update(|s| {
            s.notice = Some(Notice {
                text,
                good,
                at: Instant::now(),
            });
        });
    }
}

/// The bar, on a thread of its own. Ends when dropped.
#[derive(Debug)]
pub struct Bar {
    waker: Waker,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Bar {
    /// Shows `shared`; `send` gets what the person does (it must return at
    /// once).
    pub fn start(
        shared: &Shared,
        send: impl Fn(Command) + Send + 'static,
    ) -> std::io::Result<Self> {
        let waker = shared.waker.clone();
        let shared = shared.clone();
        let w = waker.clone();
        let thread = std::thread::Builder::new()
            .name("buddy-bar".into())
            .spawn(move || {
                // The halo shows where a button goes down.
                let pressed = bar::Pressed::default();
                let p = pressed.clone();
                let wake = w.clone();
                buddy_win::pointer::on_seen(move |s| {
                    if let buddy_win::pointer::Seen::Pressed(_) = s {
                        p.note();
                    }
                    wake.wake();
                });
                let mut view = BarView::new(shared, Box::new(send), pressed);
                if let Err(e) = panel::run(&mut view, &w) {
                    tracing::error!(target: "buddy::bar", "the bar ended: {e}");
                }
            })?;
        Ok(Self {
            waker,
            thread: Some(thread),
        })
    }
}

impl Drop for Bar {
    fn drop(&mut self) {
        self.waker.end();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
