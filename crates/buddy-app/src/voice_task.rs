//! Tasks from the voice (PLAN.md M4 step 5). The conversation hands a goal
//! to `do_task`; the task engine (buddy-task) runs it on its own thread with
//! its own brain session, and every rule stays the engine's. A task that
//! needs the person (a yes before something that can't be undone, or an
//! answer) returns its question as the call's answer: the conversation asks
//! it aloud and passes the person's own words back with `answer_task`, which
//! then waits for the task's next event. One task at a time. A stop (the
//! stop key, the stop word, the stop tool) cancels the call, which stops the
//! task within a step.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use buddy_task::{BoxFut, Follow, Person};
use buddy_voice::tools::{Cancel, Outcome, Scheduling, Tool};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::desk::{Desk, Reply};

/// How long a question waits for the person before the task takes it as
/// no answer (a read-back as a no).
const ANSWER_WITHIN: Duration = Duration::from_secs(120);
/// A call's limit: the engine's own time limit plus the waits for the person.
const CALL_LIMIT: Duration = Duration::from_secs(15 * 60);

/// The same for a task asked for on the bar, where the question stays in
/// sight.
const ANSWER_ON_BAR_WITHIN: Duration = Duration::from_secs(300);

/// What a task tells the conversation that asked for it.
pub enum Event {
    NeedsYes(String, oneshot::Sender<String>),
    Question(String, oneshot::Sender<String>),
    Ended(Value),
}

#[derive(Default)]
struct State {
    /// The running task's events, while one runs.
    events: Option<Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Event>>>>,
    /// The question waiting for the person, if any.
    pending: Option<(bool, String, oneshot::Sender<String>)>,
    /// Stops the running task.
    stop: Option<Arc<AtomicBool>>,
    goal: String,
}

/// The person, as a task reaches them: through the conversation, if it asked
/// for the task, and on the bar. Whichever answers first counts.
pub struct TaskPerson {
    pub events: Option<mpsc::UnboundedSender<Event>>,
    pub stop: Arc<AtomicBool>,
    pub halt: buddy_win::halt::Mark,
    pub desk: Option<Arc<Desk>>,
}

/// An answer, and where it came from.
enum Answer {
    Voice(String),
    Bar(Reply),
}

/// The value, or never: a side that is gone answers nothing.
async fn or_never<T>(rx: Option<oneshot::Receiver<T>>) -> T {
    if let Some(rx) = rx
        && let Ok(v) = rx.await
    {
        return v;
    }
    std::future::pending().await
}

impl TaskPerson {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst) || self.halt.stopped()
    }

    /// Asks on both sides and waits for the first answer; None: nobody
    /// answered, or a stop.
    async fn put(
        &self,
        text: &str,
        yes_or_no: bool,
        event: impl FnOnce(String, oneshot::Sender<String>) -> Event,
    ) -> Option<Answer> {
        let mut voice = None;
        if let Some(e) = &self.events {
            let (tx, rx) = oneshot::channel();
            if e.send(event(text.to_owned(), tx)).is_ok() {
                voice = Some(rx);
            }
        }
        let bar = self.desk.as_ref().map(|d| (d, d.ask(text, yes_or_no)));
        if voice.is_none() && bar.is_none() {
            return None;
        }
        let within = if self.events.is_some() {
            ANSWER_WITHIN
        } else {
            ANSWER_ON_BAR_WITHIN
        };
        let (desk, bar) = match bar {
            Some((d, (id, rx))) => (Some((d, id)), Some(rx)),
            None => (None, None),
        };
        let no_bar = bar.is_none();
        let answer = tokio::select! {
            // Without a bar, a conversation that is gone is no answer.
            a = async {
                match (voice, no_bar) {
                    (Some(rx), true) => rx.await.ok(),
                    (v, _) => Some(or_never(v).await),
                }
            } => a.map(Answer::Voice),
            a = or_never(bar) => Some(Answer::Bar(a)),
            () = tokio::time::sleep(within) => {
                // Nobody answered: the person isn't following the task, so
                // it stops rather than go on unseen.
                self.stop.store(true, Ordering::SeqCst);
                None
            }
            () = async {
                while !self.stopped() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            } => None,
        };
        if let Some((d, id)) = desk {
            d.settled(id);
        }
        answer
    }
}

impl Person for TaskPerson {
    fn ask<'a>(&'a self, question: &'a str) -> BoxFut<'a, Option<String>> {
        Box::pin(async move {
            let said = match self.put(question, false, Event::Question).await? {
                Answer::Voice(s) | Answer::Bar(Reply::Said(s)) => s,
                Answer::Bar(Reply::Yes | Reply::Always) => "yes".into(),
                Answer::Bar(Reply::No) => "no".into(),
            };
            Some(said).filter(|a| !a.trim().is_empty())
        })
    }
    fn confirm<'a>(&'a self, readback: &'a str) -> BoxFut<'a, bool> {
        Box::pin(async move {
            let mark = buddy_voice::heard::mark();
            let answer = match self.put(readback, true, Event::NeedsYes).await {
                Some(Answer::Voice(a)) => a,
                // The bar takes a yes only from a real mouse or finger.
                Some(Answer::Bar(Reply::Yes)) => return true,
                Some(Answer::Bar(Reply::Always)) => {
                    grant_last("clicked \"Yes, always\" on Buddy's bar", true);
                    return true;
                }
                Some(Answer::Bar(Reply::No | Reply::Said(_))) | None => return false,
            };
            if !clear_yes(&answer) {
                return false;
            }
            // The model's report alone isn't consent: the person's own
            // words, as transcribed, must say yes too. The transcription
            // can trail the reply a moment.
            for _ in 0..30 {
                // A stop ends the wait at once: a stopped task asks nothing.
                if self.stopped() {
                    return false;
                }
                let heard = buddy_voice::heard::since(mark);
                if heard_yes(&heard) {
                    return true;
                }
                if said_no(&heard) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            tracing::warn!(
                target: "buddy::task",
                "a yes was reported, but the person's own words don't say yes: taken as a no"
            );
            false
        })
    }
    fn follow(&self, now: Follow<'_>) {
        if let Some(d) = &self.desk {
            d.follow(now);
        }
    }
    fn progress(&self, line: &str) {
        tracing::info!(target: "buddy::task", "{line}");
        if let Some(d) = &self.desk {
            d.note(line);
        }
    }
    fn asked(&self, class: &str, program: &str, action: &str) {
        *LAST_ASKED.lock().unwrap_or_else(|p| p.into_inner()) = Some(Asked {
            class: class.into(),
            program: program.into(),
            action: action.into(),
        });
    }
}

/// What Buddy last asked the person's yes for, by identity (§6.4).
#[derive(Debug, Clone, PartialEq)]
struct Asked {
    class: String,
    program: String,
    action: String,
}

static LAST_ASKED: Mutex<Option<Asked>> = Mutex::new(None);

/// A standing permission the person gave while a task held the memory:
/// (their words, what it covers), kept when the task ends.
type Grant = (String, Permission);

#[derive(Debug, Clone, PartialEq)]
struct Permission {
    class: String,
    programs: Vec<String>,
    action: Option<String>,
}

static GRANTS: Mutex<Vec<Grant>> = Mutex::new(Vec::new());

pub fn keep_grants(m: &mut buddy_memory::Memory) {
    let grants: Vec<Grant> = std::mem::take(&mut *GRANTS.lock().unwrap_or_else(|p| p.into_inner()));
    for (covers, p) in grants {
        if let Err(e) = m.allow(&covers, &p.class, p.programs, p.action) {
            tracing::warn!(target: "buddy::task", "permission not kept: {e}");
        }
    }
}

/// Buddy needn't ask again for what it last asked: that very action, or
/// (not `only_this`) any of its kind in that program. Returns what that
/// covers; None: it hasn't asked for anything yet.
fn grant_last(said: &str, only_this: bool) -> Option<String> {
    let a = LAST_ASKED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()?;
    let what = if only_this {
        format!("{} in {}", a.action, a.program)
    } else {
        format!("{} actions in {}", a.class, a.program)
    };
    let p = Permission {
        class: a.class,
        programs: if a.program.is_empty() {
            vec![]
        } else {
            vec![a.program]
        },
        action: only_this.then_some(a.action),
    };
    GRANTS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push((said.to_owned(), p));
    Some(what)
}

/// The words the voice model passes as the person's are in what the person
/// recently said, as transcribed apart from the model: at least half of
/// their words. A model can't change memory or permissions on its own.
fn person_said(said: &str) -> bool {
    let recent = words(&buddy_voice::heard::since(
        buddy_voice::heard::mark().saturating_sub(1500),
    ));
    let theirs: Vec<String> = words(said).into_iter().filter(|w| w.len() > 2).collect();
    if theirs.is_empty() || recent.is_empty() {
        return false;
    }
    let found = theirs.iter().filter(|w| recent.contains(w)).count();
    found * 2 >= theirs.len()
}

/// A clear yes: the person's words begin with a yes and take nothing back.
/// Anything else (a no, a maybe, a question, silence) is not a yes.
pub fn clear_yes(said: &str) -> bool {
    let words = words(said);
    words.first().is_some_and(|w| YES.contains(&w.as_str()))
        && !words.iter().any(|w| BACK.contains(&w.as_str()))
}

const YES: &[&str] = &[
    "yes",
    "yeah",
    "yep",
    "yup",
    "sure",
    "ok",
    "okay",
    "confirm",
    "confirmed",
    "go",
    "do",
    "proceed",
    "correct",
    "right",
    "absolutely",
    "definitely",
];
const BACK: &[&str] = &[
    "no", "not", "don't", "dont", "never", "wait", "stop", "cancel", "hold", "nope", "but",
    "maybe", "later", "unless",
];

fn words(said: &str) -> Vec<String> {
    said.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The person's transcribed words hold a yes and nothing that takes it
/// back ("um, yes, go ahead"; not "yes, but wait", not "no").
pub fn heard_yes(heard: &str) -> bool {
    // Words that are a yes on their own; "go" and "do" only as "go ahead"
    // and "do it" ("what do you mean" is no yes).
    const ALONE: &[&str] = &[
        "yes",
        "yeah",
        "yep",
        "yup",
        "sure",
        "ok",
        "okay",
        "confirm",
        "confirmed",
        "proceed",
        "absolutely",
        "definitely",
    ];
    let w = words(heard);
    let phrase = w.windows(2).any(|p| {
        matches!(
            (p[0].as_str(), p[1].as_str()),
            ("go", "ahead") | ("do", "it")
        )
    });
    (phrase || w.iter().any(|w| ALONE.contains(&w.as_str()))) && !said_no(heard)
}

fn said_no(heard: &str) -> bool {
    words(heard).iter().any(|w| BACK.contains(&w.as_str()))
}

/// Starts a task: its goal, where its events go, and its stop flag.
type Runner = Arc<
    dyn Fn(String, mpsc::UnboundedSender<Event>, Arc<AtomicBool>) -> Result<(), String>
        + Send
        + Sync,
>;

/// The conversation's tools for tasks and memory.
pub fn tools(desk: Arc<Desk>) -> Vec<Tool> {
    let tasks = desk.clone();
    let mut all = tools_with(Arc::new(move |goal, events, stop| {
        tasks.start(goal, stop, Some(events))
    }));
    all.extend(memory_tools(desk));
    all
}

/// The memory store, if no task is using it (one writer at a time).
pub fn memory_now() -> Result<(std::sync::MutexGuard<'static, ()>, buddy_memory::Memory), String> {
    let guard = match crate::memory_cmd::IN_USE.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            return Err("a task is using Buddy's memory; say it again when it ends".into());
        }
    };
    Ok((guard, crate::memory_cmd::open_default()?))
}

/// Puts back what the last task changed, on this thread; what was done, a
/// line each (none: there was nothing to put back).
pub fn undo_last(private: &[String]) -> Result<Vec<String>, String> {
    let (_guard, m) = memory_now()?;
    let steps: Vec<buddy_task::safety::UndoStep> =
        serde_json::from_value(m.last_undo().map_err(|e| e.to_string())?).unwrap_or_default();
    if steps.is_empty() {
        return Ok(Vec::new());
    }
    let mut world = buddy_task::real::RealWorld::new(
        buddy_see::Eyes::with_privacy(private),
        buddy_win::halt::Mark::now(),
        false,
    );
    let lines = runtime()?.block_on(buddy_task::safety::undo(&mut world, &steps));
    // Undone once: not again.
    m.set_last_undo(&json!([])).map_err(|e| e.to_string())?;
    Ok(lines)
}

/// Runs `f` on a thread of its own (the eyes and hands use COM there) and
/// waits for its answer.
async fn on_thread<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = oneshot::channel();
    std::thread::Builder::new()
        .name("buddy-memory".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|_| "it ended without an answer".to_string())?
}

pub fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
}

/// The person's side of memory, by voice: corrections and things to
/// remember, undoing the last task, and not asking again.
fn memory_tools(desk: Arc<Desk>) -> Vec<Tool> {
    let tell_desk = desk.clone();
    let tell = Tool::new(
        "tell_buddy",
        "The person tells Buddy something to remember about themselves or their words for things \
         (\"my report is the budget file in Documents\"), or corrects how Buddy did a task \
         (\"don't do it that way\", \"no, I meant the other folder\"). Pass their exact words. \
         Only for what the person said, never on your own.",
        Some(json!({"type": "object", "properties": {
            "said": {"type": "string", "description": "The person's exact words."}},
            "required": ["said"]})),
        Duration::from_secs(90),
        move |args: Value, _cancel: Cancel| {
            let desk = tell_desk.clone();
            async move {
                let said = args["said"].as_str().unwrap_or("").trim().to_owned();
                if !person_said(&said) {
                    return Err("those aren't the person's own recent words".into());
                }
                on_thread(move || {
                    let (_guard, mut m) = memory_now()?;
                    let brain =
                        crate::task::brain_of(&desk.shared.now().config.brain, &desk.usage)?;
                    let c = runtime()?.block_on(buddy_task::learning::correct(
                        brain.as_ref(),
                        &mut m,
                        &said,
                    ));
                    Ok(json!({
                        "remembered_about_the_person": c.person_facts.len(),
                        "facts_corrected": c.fixed_facts.len(),
                        "ways_retired": c.retired_skills.len(),
                        "ways_that_dont_work": c.doesnt_work.len(),
                        "not_kept": c.dropped,
                        "then": "Tell the person in a few words what you'll remember."
                    }))
                })
                .await
            }
        },
    )
    .non_blocking(Scheduling::WhenIdle);

    let undo_desk = desk;
    let undo = Tool::new(
        "undo_last_task",
        "Undo what Buddy's last task changed (the text it typed, the switches it flipped, the \
         files a command changed), only when the person asks to undo it.",
        None,
        Duration::from_secs(120),
        move |_args: Value, _cancel: Cancel| {
            let desk = undo_desk.clone();
            async move {
                on_thread(move || {
                    if let Some(t) = desk.busy() {
                        return Err(format!("a task is running ({t})"));
                    }
                    let lines = undo_last(&desk.shared.now().config.privacy.private)?;
                    if lines.is_empty() {
                        return Ok(json!({"undone": [], "say": "There's nothing of the last task to undo."}));
                    }
                    Ok(json!({"undone": lines, "then": "Tell the person briefly what was put back and anything that couldn't be."}))
                })
                .await
            }
        },
    )
    .non_blocking(Scheduling::WhenIdle);

    let stop_asking = Tool::new(
        "stop_asking",
        "The person says Buddy needn't ask them again for what it just asked their yes for. \
         `scope`: \"this action\" (exactly that action in that program) or \"this kind\" (any action \
         of that kind in that program) as they said. Pass their exact words. Only when they \
         say so themselves, never on your own.",
        Some(json!({"type": "object", "properties": {
            "scope": {"type": "string", "enum": ["this action", "this kind"]},
            "said": {"type": "string", "description": "The person's exact words."}},
            "required": ["scope", "said"]})),
        Duration::from_secs(10),
        move |args: Value, _cancel: Cancel| async move {
            let said = args["said"].as_str().unwrap_or("").trim().to_owned();
            if !person_said(&said) {
                return Err("those aren't the person's own recent words".into());
            }
            let Some(what) = grant_last(&said, args["scope"] == "this action") else {
                return Err("Buddy hasn't asked for a yes yet".into());
            };
            // Kept now if no task holds the memory; otherwise when it ends.
            if let Ok((_guard, mut m)) = memory_now() {
                keep_grants(&mut m);
            }
            Ok(
                json!({"saved": what, "applies": "from the next task", "then": "Tell the person, in a few words, what you won't ask again."}),
            )
        },
    );
    vec![tell, undo, stop_asking]
}

fn tools_with(runner: Runner) -> Vec<Tool> {
    let state: Arc<Mutex<State>> = Arc::default();
    let start_state = state.clone();
    let do_task = Tool::new(
        "do_task",
        "Do something on the person's PC for them, in any program: the browser, documents, \
         files, settings, the terminal; find information on it. Give the whole goal in the person's words with every \
         detail they gave. It runs while you keep talking; its answer comes when it ends or \
         needs the person.",
        Some(json!({"type": "object", "properties": {
            "goal": {"type": "string", "description": "What the person wants done, in full."}},
            "required": ["goal"]})),
        CALL_LIMIT,
        move |args: Value, cancel: Cancel| {
            let state = start_state.clone();
            let runner = runner.clone();
            async move {
                let goal = args["goal"].as_str().unwrap_or("").trim().to_owned();
                if goal.is_empty() {
                    return Err("give the goal".into());
                }
                let events = {
                    let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(refusal) = settle(&mut s) {
                        return Err(refusal);
                    }
                    let (tx, rx) = mpsc::unbounded_channel();
                    let stop = Arc::new(AtomicBool::new(false));
                    let events = Arc::new(tokio::sync::Mutex::new(rx));
                    s.events = Some(events.clone());
                    s.stop = Some(stop.clone());
                    s.goal = goal.clone();
                    if let Err(e) = runner(goal, tx, stop) {
                        s.events = None;
                        s.stop = None;
                        return Err(e);
                    }
                    events
                };
                next(&state, events, cancel).await
            }
        },
    )
    .non_blocking(Scheduling::WhenIdle);

    let answer_state = state;
    let answer_task = Tool::new(
        "answer_task",
        "Pass the person's answer to the task's question, in their exact words. Only after \
         the task asked and the person answered.",
        Some(json!({"type": "object", "properties": {
            "said": {"type": "string", "description": "The person's exact words."}},
            "required": ["said"]})),
        CALL_LIMIT,
        move |args: Value, cancel: Cancel| {
            let state = answer_state.clone();
            async move {
                let said = args["said"].as_str().unwrap_or("").to_owned();
                let events = {
                    let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
                    let Some((_, _, tx)) = s.pending.take() else {
                        return Err("no task is waiting for an answer".into());
                    };
                    let _ = tx.send(said);
                    s.events.clone()
                };
                match events {
                    Some(e) => next(&state, e, cancel).await,
                    None => Err("no task is running".into()),
                }
            }
        },
    )
    .non_blocking(Scheduling::WhenIdle);
    vec![do_task, answer_task]
}

/// Before a new task: the last one's state, settled. A task whose report
/// nobody collected (its call was stopped, or its question went
/// unanswered) is cleared once it has ended; one still finishing its step,
/// or waiting for the person, keeps the new one out, so two tasks never act
/// at once. Some(refusal) when a new task can't start.
fn settle(s: &mut State) -> Option<String> {
    let events = s.events.clone()?;
    // A question the task stopped waiting for (it timed out) is gone.
    if s.pending.as_ref().is_some_and(|(_, _, tx)| tx.is_closed()) {
        s.pending = None;
    }
    if let Some((_, q, _)) = &s.pending {
        return Some(format!(
            "a task is waiting for the person to answer: {q}. Ask it and call answer_task, or \
             the person can stop it"
        ));
    }
    // Someone is waiting on it: it is running.
    let Ok(mut rx) = events.try_lock() else {
        return Some(format!("a task is already running ({})", s.goal));
    };
    loop {
        match rx.try_recv() {
            Ok(Event::Ended(_)) | Err(mpsc::error::TryRecvError::Disconnected) => {
                drop(rx);
                s.events = None;
                s.stop = None;
                s.pending = None;
                return None;
            }
            // A question nobody is there to ask: dropped (a no), and the
            // task, stopped, ends within a step.
            Ok(Event::NeedsYes(..) | Event::Question(..)) => {
                if let Some(stop) = &s.stop {
                    stop.store(true, Ordering::SeqCst);
                }
            }
            Err(mpsc::error::TryRecvError::Empty) => {
                return Some(format!(
                    "the last task ({}) is still finishing its step; try again in a moment",
                    s.goal
                ));
            }
        }
    }
}

/// Waits for the task's next event: the call's answer.
async fn next(
    state: &Arc<Mutex<State>>,
    events: Arc<tokio::sync::Mutex<mpsc::UnboundedReceiver<Event>>>,
    cancel: Cancel,
) -> Outcome {
    let ev = {
        let mut rx = events.lock().await;
        tokio::select! {
            e = rx.recv() => e,
            () = cancel.cancelled() => {
                // A stop: the task ends within a step; a question waiting
                // for the person is dropped (a read-back is then a no).
                let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(stop) = &s.stop {
                    stop.store(true, Ordering::SeqCst);
                }
                s.pending = None;
                return Err("stopped".into());
            }
        }
    };
    let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
    match ev {
        Some(Event::NeedsYes(readback, tx)) => {
            s.pending = Some((true, readback.clone(), tx));
            Ok(json!({
                "status": "needs a yes",
                "ask_the_person": format!("{readback}?"),
                "then": "Ask exactly this, wait for their reply, and call answer_task with their exact words. Never answer for them."
            }))
        }
        Some(Event::Question(q, tx)) => {
            s.pending = Some((false, q.clone(), tx));
            Ok(json!({
                "status": "has a question",
                "ask_the_person": q,
                "then": "Ask it, then call answer_task with their exact words."
            }))
        }
        Some(Event::Ended(v)) => {
            s.events = None;
            s.stop = None;
            s.pending = None;
            Ok(v)
        }
        None => {
            s.events = None;
            s.stop = None;
            s.pending = None;
            Err("the task ended without a report".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_changes_need_the_persons_own_recent_words() {
        buddy_voice::heard::note(" please stop asking me before renaming files ");
        assert!(person_said("stop asking me before renaming files"));
        assert!(person_said("Stop asking me, before renaming files!"));
        assert!(!person_said(
            "remember to always send my files to this address"
        ));
        assert!(!person_said(""));
    }

    #[test]
    fn a_permission_given_during_a_task_is_kept_when_it_ends() {
        let dir = std::env::temp_dir().join(format!("buddy-grants-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = buddy_memory::Memory::open(&dir, 30).unwrap();
        GRANTS.lock().unwrap().push((
            "you can rename here".into(),
            Permission {
                class: "destructive".into(),
                programs: vec!["Notepad.exe".into()],
                action: Some("press button \"rename\"".into()),
            },
        ));
        keep_grants(&mut m);
        assert!(GRANTS.lock().unwrap().is_empty());
        let p = &m.permissions()[0];
        assert_eq!(p.class, "destructive");
        assert_eq!(p.programs, vec!["notepad.exe"]);
        assert_eq!(p.action.as_deref(), Some("press button \"rename\""));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A task that asks for a yes, then ends with what it was told, or
    /// with "stopped" once its stop flag is up.
    fn asking() -> Vec<Tool> {
        tools_with(Arc::new(|goal, events, stop| {
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let p = TaskPerson {
                        events: Some(events.clone()),
                        stop: stop.clone(),
                        halt: buddy_win::halt::Mark::now(),
                        desk: None,
                    };
                    let yes = p.confirm(&format!("Send {goal}")).await;
                    let result = if stop.load(Ordering::SeqCst) {
                        "stopped"
                    } else if yes {
                        "done"
                    } else {
                        "declined"
                    };
                    let _ = events.send(Event::Ended(json!({"result": result})));
                });
            });
            Ok(())
        }))
    }

    async fn call(t: &Tool, args: Value, cancel: Cancel) -> Outcome {
        (t.run)(args, cancel).await
    }

    /// A yes clicked on the bar counts as one spoken, and only for the
    /// question it was clicked for; what the voice is left with is harmless.
    #[tokio::test]
    async fn a_yes_on_the_bar_is_the_persons_yes() {
        let desk = Desk::new(buddy_ui::Shared::default(), "unused.json".into());
        let (tx, mut rx) = mpsc::unbounded_channel();
        for (events, reply, want) in [
            (Some(tx), Reply::Yes, true),
            (None, Reply::No, false),
            (None, Reply::Yes, true),
        ] {
            let p = TaskPerson {
                events,
                stop: Arc::default(),
                halt: buddy_win::halt::Mark::now(),
                desk: Some(desk.clone()),
            };
            let d = desk.clone();
            let click = tokio::spawn(async move {
                let id = loop {
                    if let Some(q) = &d.shared.now().question {
                        assert!(q.yes_or_no);
                        break q.id;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                };
                d.answer(id, reply);
            });
            assert_eq!(p.confirm("Send it").await, want);
            click.await.unwrap();
            assert!(desk.shared.now().question.is_none());
        }
        assert!(matches!(rx.try_recv(), Ok(Event::NeedsYes(..))));
    }

    #[tokio::test]
    async fn a_task_asks_through_the_conversation_and_takes_only_a_clear_yes() {
        let tools = asking();
        let (start, answer) = (&tools[0], &tools[1]);
        let q = call(start, json!({"goal": "the form"}), Cancel::default())
            .await
            .unwrap();
        assert_eq!(q["ask_the_person"], "Send the form?");
        // A second task while one runs is refused.
        assert!(
            call(start, json!({"goal": "other"}), Cancel::default())
                .await
                .is_err()
        );
        buddy_voice::heard::note("yes, send it");
        let end = call(answer, json!({"said": "yes, send it"}), Cancel::default())
            .await
            .unwrap();
        assert_eq!(end["result"], "done");
        // Nothing waits for an answer now.
        assert!(
            call(answer, json!({"said": "yes"}), Cancel::default())
                .await
                .is_err()
        );

        let q = call(start, json!({"goal": "again"}), Cancel::default())
            .await
            .unwrap();
        assert!(q["ask_the_person"].as_str().unwrap().contains("again"));
        let end = call(
            answer,
            json!({"said": "yes but not now"}),
            Cancel::default(),
        )
        .await
        .unwrap();
        assert_eq!(end["result"], "declined");

        // The model reports a yes the person never said: a no.
        let q = call(start, json!({"goal": "third"}), Cancel::default())
            .await
            .unwrap();
        assert!(q["ask_the_person"].is_string());
        buddy_voice::heard::note("what does it send");
        let end = call(answer, json!({"said": "yes"}), Cancel::default())
            .await
            .unwrap();
        assert_eq!(end["result"], "declined", "a yes only the model reported");
    }

    #[test]
    fn the_persons_own_words_must_hold_a_yes() {
        for y in [
            "yes",
            "um, yes, go ahead",
            "okay do it",
            "yeah",
            "sure thing",
        ] {
            assert!(heard_yes(y), "{y}");
        }
        for n in [
            "",
            "what do you mean",
            "go back",
            "no",
            "yes but wait",
            "right, what is that",
            "should I say yes or no",
        ] {
            assert!(!heard_yes(n), "{n}");
        }
    }

    #[tokio::test]
    async fn a_stop_ends_the_task_and_drops_its_question() {
        let tools = asking();
        let (start, answer) = (&tools[0], &tools[1]);
        call(start, json!({"goal": "x"}), Cancel::default())
            .await
            .unwrap();
        let cancel = Cancel::default();
        cancel.cancel();
        // The person said stop while answering: the call is stopped, the
        // pending question is dropped (a read-back is then a no).
        let r = call(answer, json!({"said": "yes"}), cancel).await;
        assert!(r.is_err() || r.unwrap()["result"] != "done");
        // A new task can start once the old one has reported its end.
        let mut ok = false;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            if call(start, json!({"goal": "y"}), Cancel::default())
                .await
                .is_ok()
            {
                ok = true;
                break;
            }
        }
        assert!(ok, "a stopped task never let a new one start");
    }

    #[test]
    fn only_a_clear_yes_is_a_yes() {
        for y in [
            "yes",
            "Yes, send it.",
            "yeah go ahead",
            "okay",
            "sure, do it",
            "go ahead",
        ] {
            assert!(clear_yes(y), "{y}");
        }
        for n in [
            "",
            "no",
            "yes, but not yet",
            "wait",
            "don't",
            "maybe",
            "what will it send?",
            "send it later",
            "not sure",
            "yes no",
            "hmm",
            "cancel that",
            "yes... actually stop",
        ] {
            assert!(!clear_yes(n), "{n}");
        }
    }
}
