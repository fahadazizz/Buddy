//! Buddy on screen: the bar at the top, with a box to type a task in, what
//! Buddy is doing, its questions, and the settings. It only shows a
//! [`State`] and sends [`Command`]s; what they do is the app's.
#![forbid(unsafe_code)]

mod bar;
mod logo;
mod settings;
mod theme;
mod ui;

use std::collections::BTreeMap;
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

/// How a task ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Done,
    /// Not done, or not known to be.
    NotDone,
    Stopped,
}

/// The task under way, or the last one.
#[derive(Debug, Clone)]
pub struct Task {
    pub goal: String,
    pub started: Instant,
    pub plan: Vec<String>,
    /// The part of the plan it is on.
    pub at: usize,
    pub steps: Vec<Step>,
    pub thinking: bool,
    pub checking: bool,
    /// Something worth saying meanwhile ("waiting for the free limit").
    pub note: Option<String>,
    /// How it ended, what Buddy says about it, and when.
    pub ended: Option<(Ending, String, Instant)>,
    /// It changed something that can be put back.
    pub undo: bool,
}

/// A question the task waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: u64,
    pub text: String,
    /// Needs a yes or a no; otherwise words.
    pub yes_or_no: bool,
}

/// One thing Buddy remembers, as listed in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memo {
    pub id: String,
    pub title: String,
    pub detail: String,
}

/// What Buddy remembers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memories {
    pub facts: Vec<Memo>,
    pub skills: Vec<Memo>,
    pub permissions: Vec<Memo>,
    pub tasks: Vec<Memo>,
    /// Finished tasks still to be learned from.
    pub to_learn: usize,
    /// Why it can't be shown now, if it can't.
    pub trouble: Option<String>,
}

/// Something to tell the person, shown for a few seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub good: bool,
    pub at: Instant,
}

/// The AI, tried out from the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trial {
    Running,
    Works(String),
    Fails(String),
}

/// Everything the bar shows.
#[derive(Debug, Clone, Default)]
pub struct State {
    pub config: Config,
    pub voice: Voice,
    pub task: Option<Task>,
    pub question: Option<Question>,
    pub learning: bool,
    /// The pointer is being shown off from the settings.
    pub trying_mouse: bool,
    pub notice: Option<Notice>,
    /// Services with a stored key.
    pub keys: Vec<String>,
    /// The models each service offers, once asked for.
    pub models: BTreeMap<String, Vec<String>>,
    pub trial: Option<Trial>,
    pub memories: Option<Memories>,
    pub starts_with_windows: bool,
    /// How many changes to the settings were refused: the settings show what
    /// is in force again.
    pub refused: u32,
    pub version: String,
}

/// Something the person did on the bar.
#[derive(Debug)]
pub enum Command {
    /// Do this task.
    Ask(String),
    /// Stop everything Buddy is doing.
    Stop,
    /// Put back what the last task changed.
    Undo,
    /// The answer to question `id`: a yes or a no the person clicked.
    Answer(u64, bool),
    /// A yes, and no asking again for this very action.
    Always(u64),
    /// The answer to question `id`, in words.
    Say(u64, String),
    /// These settings from now on.
    Save(Box<Config>),
    SetKey(String, Secret),
    RemoveKey(String),
    /// Fetch the list of models of this service.
    ListModels(String),
    /// Try the AI the settings name.
    TryBrain,
    /// Move the pointer a little, to see how it moves.
    TryMouse,
    /// Read what Buddy remembers.
    LoadMemories,
    Remember(String),
    Forget(String),
    ForgetEverything,
    /// Learn now from finished tasks.
    Learn,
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
