//! The bar's screens, drawn without a window. The first test walks through
//! them as a person would; the second saves them as pictures to look at:
//!
//! LOOKS=<folder> cargo test -p buddy-ui --test looks -- --ignored

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use buddy_ui::{
    BarView, Command, Ending, Memo, Memories, Question, Shared, State, Step, Task, Voice,
};
use buddy_win::canvas::Canvas;
use buddy_win::panel::{Input, Output, Pick, Typed, View};

struct Desk {
    view: BarView,
    canvas: Canvas,
    shared: Shared,
    sent: Arc<Mutex<Vec<String>>>,
    last: Option<Output>,
}

impl Desk {
    fn new(state: State, scale: f32) -> Self {
        let shared = Shared::new(state);
        let sent: Arc<Mutex<Vec<String>>> = Arc::default();
        let s = sent.clone();
        let view = BarView::new(
            shared.clone(),
            Box::new(move |c: Command| s.lock().unwrap().push(format!("{c:?}"))),
            Default::default(),
        );
        let (w, h) = view.extent();
        Self {
            view,
            canvas: Canvas::new(w, h, scale).unwrap(),
            shared,
            sent,
            last: None,
        }
    }

    fn frame(&mut self, i: &Input) -> Output {
        let mut out = None;
        let v = &mut self.view;
        self.canvas.draw(|c| out = Some(v.frame(i, c))).unwrap();
        self.last = out.clone();
        out.unwrap()
    }

    /// Pictures until nothing moves any more (the clock runs on its own).
    fn settle(&mut self, mouse: Option<(f32, f32)>) {
        for _ in 0..45 {
            std::thread::sleep(Duration::from_millis(14));
            self.frame(&Input {
                mouse,
                screen: 1920.0,
                focused: true,
                ..Input::default()
            });
        }
    }

    fn click(&mut self, at: (f32, f32), genuine: bool) {
        let i = |pressed, down, released| Input {
            mouse: Some(at),
            pressed,
            down,
            released,
            genuine,
            screen: 1920.0,
            focused: true,
            ..Input::default()
        };
        self.frame(&i(true, true, false));
        self.frame(&i(false, false, true));
    }

    fn sent(&self) -> Vec<String> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }

    fn save(&self, dir: &str, name: &str) {
        let (w, h, p) = self.canvas.pixels();
        // Over a made-up desktop, to see the see-through parts.
        let mut img = image::RgbImage::new(w, h);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let i = ((y * w + x) * 4) as usize;
            let a = 255 - u32::from(p[i + 3]);
            let back = [
                90 + (x * 80 / w) as u8,
                120 + (y * 60 / h) as u8,
                150 + (x * 60 / w) as u8,
            ];
            for c in 0..3 {
                px.0[c] = (u32::from(p[i + 2 - c]) + u32::from(back[c]) * a / 255).min(255) as u8;
            }
        }
        img.save(format!("{dir}/{name}.png")).unwrap();
    }
}

fn working() -> Task {
    let step = |what: &str, ok| Step {
        what: what.into(),
        ok,
    };
    Task {
        goal: "Find the cheapest flight to Lahore next Friday and put it in my notes".into(),
        started: Instant::now(),
        plan: vec![
            "open a flight search in the browser".into(),
            "search flights to Lahore for next Friday".into(),
            "read the cheapest one".into(),
            "write it into the notes".into(),
        ],
        at: 1,
        steps: vec![
            step("open Brave", Some(true)),
            step(
                "type \"flights to lahore\" into the address bar",
                Some(true),
            ),
            step("press the date button", None),
        ],
        thinking: false,
        checking: false,
        note: None,
        ended: None,
        undo: false,
    }
}

fn state() -> State {
    State {
        voice: Voice::Ready,
        keys: vec!["gemini".into(), "openrouter".into()],
        version: "1.0.0".into(),
        ..State::default()
    }
}

/// A picture: its name, the state, what is picked in the menu, where the
/// mouse is, and the page of the settings.
type Job = (
    &'static str,
    State,
    Option<Pick>,
    Option<(f32, f32)>,
    Option<usize>,
);

/// The middle of the pill, and of the card's text box when nothing runs.
const PILL: (f32, f32) = (430.0, 20.0);

#[test]
fn a_task_can_be_typed_and_a_question_answered() {
    let mut d = Desk::new(state(), 1.0);
    d.settle(None);
    let small = d.last.as_ref().unwrap().hot[0];
    d.settle(Some(PILL));
    let card = d.last.as_ref().unwrap().hot[0];
    assert!(card.w > small.w * 3.0, "pointing at it opens the card");

    // The text box is the first thing under the title.
    d.click((400.0, card.y + 74.0), true);
    assert!(d.last.as_ref().unwrap().keyboard, "it takes the keyboard");
    let mut typed: Vec<Typed> = "open my notes".chars().map(Typed::Char).collect();
    typed.push(Typed::Key {
        vk: 0x0D,
        ctrl: false,
        shift: false,
    });
    d.frame(&Input {
        typed,
        focused: true,
        screen: 1920.0,
        ..Input::default()
    });
    assert_eq!(d.sent(), [r#"Ask("open my notes")"#]);

    // A question opens the card by itself; only a real click is a yes.
    d.settle(None);
    d.shared.update(|s| {
        s.task = Some(working());
        s.question = Some(Question {
            id: 9,
            text: "Delete 3 files from Documents".into(),
            yes_or_no: true,
        });
    });
    d.settle(None);
    let card = d.last.as_ref().unwrap().hot[0];
    assert!(card.w > 400.0, "it opened");
    let yes = (
        card.x + 60.0,
        card.y + 14.0 + 40.0 + 12.0 + 18.0 + 10.0 + 14.0,
    );
    d.click(yes, false);
    assert_eq!(
        d.sent(),
        Vec::<String>::new(),
        "a program's click is no yes"
    );
    d.click(yes, true);
    assert_eq!(d.sent(), ["Answer(9, true)"]);
}

#[test]
fn a_setting_changed_is_saved_at_once() {
    let mut d = Desk::new(state(), 1.0);
    d.frame(&Input {
        pick: Some(Pick::Settings),
        ..Input::default()
    });
    d.settle(None);
    assert_eq!(
        d.sent(),
        ["LoadMemories", "ListModels(\"live\")"],
        "what the first page shows"
    );
    // "Mouse", the fourth page, then "Instantly".
    let a = d.last.as_ref().unwrap().hot[0];
    d.click((a.x + 80.0, a.y + 60.0 + 3.0 * 38.0 + 17.0), true);
    d.settle(None);
    d.click((a.right() - 28.0 - 50.0, a.y + 58.0 + 2.0 + 17.0), true);
    let sent = d.sent();
    assert!(
        sent.len() == 1 && sent[0].contains("motion: Instant"),
        "{sent:?}"
    );
}

#[test]
#[ignore = "writes pictures to look at"]
fn pictures() {
    let dir = std::env::var("LOOKS").expect("LOOKS names a folder");
    let shot = |name: &str, state: State, pick: Option<Pick>, mouse, page: Option<usize>| {
        let mut d = Desk::new(state, 1.5);
        if pick.is_some() {
            d.frame(&Input {
                pick,
                ..Input::default()
            });
        }
        d.settle(mouse);
        if let Some(n) = page {
            let a = d.last.as_ref().unwrap().hot[0];
            d.click((a.x + 80.0, a.y + 60.0 + n as f32 * 38.0 + 17.0), true);
            d.settle(None);
        }
        d.save(&dir, name);
    };
    let with = |f: &dyn Fn(&mut State)| {
        let mut s = state();
        f(&mut s);
        s
    };
    let memo = |id: &str, t: &str, d: &str| Memo {
        id: id.into(),
        title: t.into(),
        detail: d.into(),
    };
    let full = with(&|s| {
        s.memories = Some(Memories {
            facts: vec![
                memo(
                    "f1",
                    "my report is the budget file in Documents",
                    "You said it",
                ),
                memo("f2", "Ctrl+S opens the save window", "notepad.exe"),
            ],
            skills: vec![memo(
                "s1",
                "rename a file",
                "explorer.exe · used 4 times · proven",
            )],
            permissions: vec![],
            tasks: vec![memo("t1", "open my notes", "Done · today")],
            to_learn: 3,
            trouble: None,
        });
        s.config.brain.checks = "openrouter:nvidia/nemotron-3.5-super-vl:free".into();
        s.config.privacy.private = vec!["MyBank.exe".into()];
    });
    std::thread::scope(|t| {
        let jobs: Vec<Job> = vec![
            ("1-resting", state(), None, None, None),
            (
                "2-listening",
                with(&|s| s.voice = Voice::Listening),
                None,
                None,
                None,
            ),
            (
                "3-working-pill",
                with(&|s| s.task = Some(working())),
                None,
                None,
                None,
            ),
            ("4-card", state(), None, Some(PILL), None),
            (
                "5-working",
                with(&|s| s.task = Some(working())),
                None,
                Some(PILL),
                None,
            ),
            (
                "6-question",
                with(&|s| {
                    s.task = Some(working());
                    s.question = Some(Question {
                        id: 1,
                        text: "Delete 3 files from Documents: a.txt, b.txt, c.txt".into(),
                        yes_or_no: true,
                    });
                }),
                None,
                None,
                None,
            ),
            (
                "7-done",
                with(&|s| {
                    let mut t = working();
                    t.ended = Some((
                        Ending::Done,
                        "The cheapest is PKR 24,300 at 7:15 in the morning; it's in your notes."
                            .into(),
                        Instant::now(),
                    ));
                    t.undo = true;
                    s.task = Some(t);
                }),
                None,
                Some(PILL),
                None,
            ),
            ("a-ai", full.clone(), Some(Pick::Settings), None, None),
            ("b-keys", full.clone(), Some(Pick::Settings), None, Some(1)),
            ("c-voice", full.clone(), Some(Pick::Settings), None, Some(2)),
            ("d-mouse", full.clone(), Some(Pick::Settings), None, Some(3)),
            (
                "e-memory",
                full.clone(),
                Some(Pick::Settings),
                None,
                Some(4),
            ),
            (
                "f-safety",
                full.clone(),
                Some(Pick::Settings),
                None,
                Some(5),
            ),
            (
                "g-general",
                full.clone(),
                Some(Pick::Settings),
                None,
                Some(6),
            ),
        ];
        for (name, state, pick, mouse, page) in jobs {
            let shot = &shot;
            t.spawn(move || shot(name, state, pick, mouse, page));
        }
    });
}
