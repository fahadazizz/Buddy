//! What Buddy can do on the PC, and the screen as it is afterwards. Nothing
//! here knows any app: it points, types, opens, and says what changed.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use buddy_core::{Chord, Point, Rect};
use buddy_see::Eyes;
use buddy_win::halt::Mark;
use buddy_win::pointer::{self, Button, Step};
use buddy_win::{Frame, Handle, WindowInfo, input};
use serde_json::{Value, json};

/// The picture's long side: enough to read small text.
const PICTURE: u32 = 1600;
/// The side of the squares two pictures are compared in, in pixels.
const BLOCK: usize = 24;

/// The screen as the AI is shown it.
#[derive(Debug)]
pub struct Scene {
    pub jpeg: Vec<u8>,
    pub facts: String,
}

impl Scene {
    /// What something gave that shows nothing new on the screen.
    pub fn told(facts: String) -> Self {
        Self {
            jpeg: Vec::new(),
            facts,
        }
    }
}

pub struct Hands {
    eyes: Eyes,
    /// The last picture, which the AI's places refer to.
    shown: Mutex<Frame>,
    /// The last action had changed little when that picture was taken: what it
    /// started may still be on its way.
    waiting: AtomicBool,
}

impl std::fmt::Debug for Hands {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Hands")
    }
}

pub fn tools() -> Vec<Value> {
    let place = |what: &str| json!({"type": "INTEGER", "description": what});
    let text = |what: &str| json!({"type": "STRING", "description": what});
    let tool = |name: &str, about: &str, required: &[&str], properties: Value| {
        json!({"name": name, "description": about, "behavior": "BLOCKING",
            "parameters": {"type": "OBJECT", "required": required, "properties": properties}})
    };
    let (x, y) = (
        place("0 (left edge) to 1000 (right edge) of the picture"),
        place("0 (top edge) to 1000 (bottom edge) of the picture"),
    );
    let effect = json!({"type": "STRING", "enum": crate::guard::EFFECTS,
        "description": "what this very action causes by itself. nothing: looking, opening, searching, \
            selecting, filling in, opening a menu, any step before the last. sends: other people get \
            a message or a post. pays, deletes, installs (or removes a program), account (changes \
            its settings): only the last step, that does it"});
    let thing = text(
        "unless the effect is nothing: the name of what it happens to, exactly as the \
        screen shows it",
    );
    vec![
        tool(
            "click",
            "Clicks a place on the screen.",
            &["target", "x", "y", "effect"],
            json!({"effect": effect, "thing": thing, "target": text("what is there, in a few words"), "x": x, "y": y,
                "button": {"type": "STRING", "enum": ["left", "right", "middle", "none"],
                    "description": "none: only points there, for what shows under the pointer"},
                "holding": text("keys held meanwhile, such as Ctrl or Ctrl+Shift, to select several"),
                "times": place("2 for a double click")}),
        ),
        tool(
            "type",
            "Clicks the field at x, y and types into it. Leave x and y out only when the cursor is \
             visibly in the right place already.",
            &["text", "into", "effect"],
            json!({"effect": effect, "thing": thing, "x": x, "y": y, "text": text("the text; a line break presses Enter"),
                "into": {"type": "STRING", "enum": ["an empty field", "a field, in place of the text it holds", "text that stays, at the cursor"],
                    "description": "what is there now, as the picture shows it"},
                "enter": {"type": "BOOLEAN", "description": "true: presses Enter afterwards"}}),
        ),
        tool(
            "press",
            "Presses a key or a shortcut.",
            &["keys", "effect"],
            json!({"effect": effect, "thing": thing, "keys": text("such as Enter, Escape, Ctrl+S; several in a row with spaces between")}),
        ),
        tool(
            "scroll",
            "Turns the mouse wheel over a place.",
            &["x", "y", "direction"],
            json!({"x": x, "y": y,
                "direction": {"type": "STRING", "enum": ["up", "down", "left", "right"]},
                "notches": place("1 to 30; 5 is about half a screen"),
                "until_they_speak": {"type": "BOOLEAN", "description": "true: keeps scrolling slowly \
                    by itself until the person speaks or the end is reached"}}),
        ),
        tool(
            "drag",
            "Presses the left button at one place, moves to another and lets go.",
            &["x", "y", "to_x", "to_y", "effect"],
            json!({"effect": effect, "thing": thing, "x": x, "y": y, "to_x": x, "to_y": y}),
        ),
        tool(
            "open",
            "Starts an app by its name, or opens a web site by its address (which never goes into \
             a page's own search box), or a file or folder by its full path. It makes a new window or tab every time: only for something that isn't open yet.",
            &["what"],
            json!({"what": text("the app's name, the address or the path")}),
        ),
        tool(
            "switch",
            "Brings an open window to the front.",
            &["window"],
            json!({"window": text("its title, or part of it")}),
        ),
        tool(
            "look",
            "Waits until the screen changes and comes to rest, then shows it. For something still \
             loading or working.",
            &["seconds"],
            json!({"seconds": place("the longest to wait, 0 to 20")}),
        ),
    ]
}

/// The squares that differ between two pictures: their share of all squares,
/// and the area holding them, in places of 0 to 1000.
fn differing(a: &Frame, b: &Frame) -> Option<(f64, Rect)> {
    if (a.width, a.height) != (b.width, b.height) || a.origin != b.origin {
        return Some((1.0, Rect::new(0, 0, 1000, 1000)));
    }
    let (w, h) = (a.width as usize, a.height as usize);
    let (mut n, mut all) = (0usize, 0usize);
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for by in (0..h).step_by(BLOCK) {
        for bx in (0..w).step_by(BLOCK) {
            all += 1;
            let same = (by..(by + BLOCK).min(h)).step_by(2).all(|y| {
                let from = (y * w + bx) * 4;
                let to = (y * w + (bx + BLOCK).min(w)) * 4;
                a.bgra[from..to]
                    .iter()
                    .zip(&b.bgra[from..to])
                    .step_by(3)
                    .all(|(p, q)| p.abs_diff(*q) < 12)
            });
            if !same {
                n += 1;
                (x0, y0) = (x0.min(bx), y0.min(by));
                (x1, y1) = (x1.max((bx + BLOCK).min(w)), y1.max((by + BLOCK).min(h)));
            }
        }
    }
    let part = |v: usize, of: usize| (v * 1000 / of.max(1)) as i32;
    (n > 0).then(|| {
        let (l, t) = (part(x0, w), part(y0, h));
        let area = Rect::new(l, t, part(x1, w) - l, part(y1, h) - t);
        (n as f64 / all as f64, area)
    })
}

/// Whether the screen has moved on from the picture an action was chosen from:
/// a good part of it is different, also around `spot` if it points at one.
fn moved_on(shown: &Frame, now: &Frame, spot: Option<(f64, f64)>) -> bool {
    let Some((part, _)) = differing(shown, now) else {
        return false;
    };
    let Some((x, y)) = spot else {
        return part > 0.25;
    };
    part > 0.1 && differing(&around(shown, x, y), &around(now, x, y)).is_some()
}

/// The piece of a picture around a place of 0 to 1000.
fn around(f: &Frame, x: f64, y: f64) -> Frame {
    let on = |v: f64, size: u32| (v / 1000.0 * f64::from(size)) as usize;
    let (w, h) = (f.width as usize, f.height as usize);
    let (cx, cy) = (on(x, f.width), on(y, f.height));
    let (x0, x1) = (cx.saturating_sub(60).min(w), (cx + 60).min(w));
    let (y0, y1) = (cy.saturating_sub(24).min(h), (cy + 24).min(h));
    let rows = (y0..y1).flat_map(|r| &f.bgra[(r * w + x0) * 4..(r * w + x1) * 4]);
    Frame {
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
        bgra: rows.copied().collect(),
        ..Frame::default()
    }
}

/// Everything on the screen big enough to matter, and whether it is an app's
/// window; if not, it is a menu or a box.
fn shown_windows() -> Vec<(WindowInfo, bool)> {
    let apps = buddy_win::display::app_windows();
    buddy_win::display::visible_windows()
        .into_iter()
        .filter(|w| !w.minimized && w.rect.w >= 60 && w.rect.h >= 40)
        .map(|w| {
            let app = apps.iter().any(|a| a.handle == w.handle);
            (w, app)
        })
        .collect()
}

/// Keys in a row with spaces between, where "Ctrl + S" and "ctrl s" are one
/// shortcut: Ctrl by itself does nothing.
fn one_by_one(keys: &str) -> String {
    let mut out = String::new();
    let mut held = true;
    for k in keys.replace('+', " + ").split_whitespace() {
        if k == "+" {
            held = true;
            continue;
        }
        if !out.is_empty() {
            out.push(if held { '+' } else { ' ' });
        }
        out += k;
        let k = k.to_lowercase();
        held = ["ctrl", "control", "alt", "shift", "win", "super", "meta"].contains(&k.as_str());
    }
    out
}

/// How far apart two names are, in letters to change.
fn apart(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.to_lowercase().chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, c) in a.to_lowercase().chars().enumerate() {
        let mut corner = row[0];
        row[0] = i + 1;
        for (j, d) in b.iter().enumerate() {
            let change = corner + usize::from(c != *d);
            corner = row[j + 1];
            row[j + 1] = change.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}

impl Hands {
    pub fn new(private: &[String]) -> Self {
        Self {
            eyes: Eyes::with_privacy(private),
            shown: Mutex::new(Frame::default()),
            waiting: AtomicBool::new(false),
        }
    }

    fn title(&self, w: &WindowInfo) -> String {
        if self.eyes.is_private(w) {
            return "a private window (you can't see or use it)".into();
        }
        let program = w.process.as_deref().unwrap_or("unknown program");
        format!("\"{}\" ({program})", w.title)
    }

    /// The screen now. `note` is what the last action did.
    pub async fn scene(&self, note: &str) -> Result<Scene, String> {
        let (frame, _, front) = self.eyes.picture().await.map_err(|e| e.to_string())?;
        self.show(frame, front, note)
    }

    /// The window in front as text: its controls and what is written in it,
    /// with places as on the picture.
    pub async fn text(&self) -> Result<String, String> {
        let seen = self.eyes.look(buddy_see::Options::default()).await;
        Ok(seen.map_err(|e| e.to_string())?.describe_on_screen())
    }

    fn show(&self, frame: Frame, front: Option<WindowInfo>, note: &str) -> Result<Scene, String> {
        let jpeg = buddy_win::jpeg::jpeg(&frame, PICTURE)?;
        *self.shown.lock().unwrap() = frame;
        let in_front = front.as_ref().map_or("none".into(), |w| self.title(w));
        let others: Vec<String> = buddy_win::display::app_windows()
            .iter()
            .filter(|w| front.as_ref().is_none_or(|f| f.handle != w.handle))
            .filter(|w| !self.eyes.is_private(w))
            .take(15)
            .map(|w| self.title(w))
            .collect();
        let others = if others.is_empty() {
            "none".into()
        } else {
            others.join(", ")
        };
        Ok(Scene {
            jpeg,
            facts: format!("{note}\nWindow in front: {in_front}\nOther open windows: {others}"),
        })
    }

    /// Waits for the screen to come to rest after an action, then shows it
    /// and says what changed. `slow`: something is opening, which can take
    /// seconds to show anything.
    async fn after(&self, before: &Frame, did: &str, slow: bool) -> Result<Scene, String> {
        let started = Instant::now();
        let (first, rest) = if slow { (6000, 9000) } else { (1100, 2200) };
        let mut last: Option<Frame> = None;
        loop {
            tokio::time::sleep(Duration::from_millis(110)).await;
            let (frame, _, front) = self.eyes.picture().await.map_err(|e| e.to_string())?;
            let took = started.elapsed().as_millis();
            let change = differing(before, &frame);
            // A blinking cursor or a clock is not the app at work.
            let calm = last
                .as_ref()
                .is_some_and(|l| differing(l, &frame).is_none_or(|(part, _)| part < 0.004));
            let begun = change.as_ref().is_some_and(|(p, _)| {
                // A small change is often only the start of a larger one.
                if slow {
                    *p > 0.02 || took >= 1500
                } else {
                    *p > 0.05
                }
            });
            if (calm && (begun || took >= first)) || took >= rest {
                let part = change.as_ref().map_or(0.0, |(part, _)| *part);
                self.waiting.store(part < 0.1, Relaxed);
                let what = match change {
                    None => "Nothing on the screen changed.".to_owned(),
                    Some((part, r)) => format!(
                        "{} of the screen changed, between {},{} and {},{}.",
                        if part < 0.01 {
                            "Less than 1%".into()
                        } else {
                            format!("{:.0}%", part * 100.0)
                        },
                        r.x,
                        r.y,
                        r.x + r.w,
                        r.y + r.h
                    ),
                };
                return self.show(frame, front, &format!("{did} {what}"));
            }
            last = Some(frame);
        }
    }

    /// Until the screen differs from the last picture and is at rest.
    async fn wait(&self, longest: Duration, halt: Mark) -> Result<(), String> {
        let started = Instant::now();
        let shown = self.shown.lock().unwrap().clone();
        let mut last = shown.clone();
        let mut calm_since = Instant::now();
        while started.elapsed() < longest && !halt.stopped() {
            tokio::time::sleep(Duration::from_millis(120)).await;
            let frame = self.eyes.picture().await.map_err(|e| e.to_string())?.0;
            if differing(&last, &frame).is_some_and(|(part, _)| part >= 0.004) {
                calm_since = Instant::now();
            }
            let changed = differing(&shown, &frame).is_some_and(|(part, _)| part > 0.02);
            if changed && calm_since.elapsed() > Duration::from_millis(400) {
                break;
            }
            last = frame;
        }
        Ok(())
    }

    /// Scrolls step by step until the person speaks, or nothing moves any more.
    async fn scroll_on(
        &self,
        w: Handle,
        over: Handle,
        steps: Vec<Step>,
        at: Point,
        halt: Mark,
    ) -> Result<String, String> {
        let started = Instant::now();
        let mut last = self.eyes.picture().await.map_err(|e| e.to_string())?.0;
        let mut still = 0;
        while !halt.stopped() && started.elapsed() < Duration::from_secs(60) {
            let step = point(w, over, steps.clone(), at, halt).await;
            if halt.stopped() {
                break;
            }
            step?;
            tokio::time::sleep(Duration::from_millis(350)).await;
            let now = self.eyes.picture().await.map_err(|e| e.to_string())?.0;
            let moved = differing(&last, &now).is_some_and(|(part, _)| part > 0.01);
            still = if moved { 0 } else { still + 1 };
            if still == 3 {
                return Ok("Scrolled to the end; it has stopped.".into());
            }
            last = now;
        }
        Ok("Scrolled for a while; it has stopped.".into())
    }

    /// Windows, menus and boxes that came or went since `before`.
    fn came_and_went(&self, before: &[(WindowInfo, bool)], clicked: bool) -> String {
        let now = shown_windows();
        let new = |a: &[(WindowInfo, bool)], b: &[(WindowInfo, bool)]| -> Vec<(WindowInfo, bool)> {
            a.iter()
                .filter(|(w, _)| !b.iter().any(|(o, _)| o.handle == w.handle))
                .cloned()
                .collect()
        };
        let names = |list: &[(WindowInfo, bool)]| {
            let mut names: Vec<String> = list
                .iter()
                .map(|(w, app)| match (app, w.title.is_empty()) {
                    (true, _) => self.title(w),
                    (false, true) => "a menu or box".into(),
                    (false, false) => format!("a menu or box, {}", self.title(w)),
                })
                .collect();
            names.dedup();
            names.join(", ")
        };
        let (came, went) = (new(&now, before), new(before, &now));
        let mut note = String::new();
        if !came.is_empty() {
            note += &format!(" Appeared: {}.", names(&came));
        }
        if !went.is_empty() {
            note += &format!(" Gone: {}.", names(&went));
        }
        if clicked && came.is_empty() && went.iter().any(|(_, app)| !app) {
            note += " A click beside an open menu often only closes the menu: if what you clicked \
                     did nothing, click it again.";
        }
        note
    }

    /// The point the AI means, and the window that shows there.
    fn at(&self, args: &Value, x: &str, y: &str) -> Result<(Point, Handle), String> {
        let n = |k: &str| {
            args[k]
                .as_f64()
                .filter(|v| (0.0..=1000.0).contains(v))
                .ok_or(format!("{k} must be a number from 0 to 1000"))
        };
        // Buddy's own bar lets the click through to what is under it.
        buddy_win::overlay::step_aside();
        let r = self.shown.lock().unwrap().screen_rect();
        let on = |v: f64, size: i32| ((v / 1000.0 * f64::from(size)) as i32).min(size - 1);
        let p = Point {
            x: r.x + on(n(x)?, r.w),
            y: r.y + on(n(y)?, r.h),
        };
        let window = pointer::window_at(p);
        self.usable(&buddy_win::display::window_info(window))?;
        Ok((p, window))
    }

    /// The window in front to work from, and the one at the spot itself: a
    /// menu, a list that dropped down or the taskbar never comes to the front.
    async fn reach(&self, spot: Handle) -> Result<(Handle, Handle), String> {
        let front = buddy_win::display::foreground_window().map(|w| w.handle);
        if front == Some(spot) {
            return Ok((spot, spot));
        }
        let app = buddy_win::display::app_windows()
            .iter()
            .any(|w| w.handle == spot);
        match front {
            Some(f) if !app => Ok((f, spot)),
            _ => {
                self.eyes.bring_to_front(spot).await?;
                Ok((spot, spot))
            }
        }
    }

    fn usable(&self, w: &WindowInfo) -> Result<(), String> {
        if self.eyes.is_private(w) {
            return Err("that is a private window: you don't use it".into());
        }
        if w.elevated == Some(true) {
            return Err("that window runs as administrator: only the person can use it".into());
        }
        Ok(())
    }

    fn front(&self) -> Result<Handle, String> {
        let w = buddy_win::display::foreground_window().ok_or("no window is in front")?;
        self.usable(&w)?;
        Ok(w.handle)
    }

    /// Does what the AI asked. Ok: the screen afterwards. Err: why it was
    /// not done.
    pub async fn act(&self, name: &str, args: &Value, halt: Mark) -> Result<Scene, String> {
        let before = self.eyes.picture().await.map_err(|e| e.to_string())?.0;
        // A page that shows up late makes the last click look like a miss, and
        // the next one would land on whatever is there now. Held back once.
        if self.waiting.swap(false, Relaxed) && name != "look" {
            let spot = args["x"].as_f64().zip(args["y"].as_f64());
            if moved_on(&self.shown.lock().unwrap(), &before, spot) {
                return Err(
                    "the last action has only now taken effect, after the picture you \
                            chose this from. Look at the new picture: what you wanted may be \
                            there already"
                        .into(),
                );
            }
        }
        let windows = shown_windows();
        let say = |k: &str| args[k].as_str().unwrap_or_default().trim().to_owned();
        let yes = |k: &str| args[k].as_bool() == Some(true);
        let mut slow = false;
        let did = match name {
            "click" => {
                let (p, w) = self.at(args, "x", "y")?;
                let (w, over) = self.reach(w).await?;
                let button = match say("button").as_str() {
                    "right" => Button::Right,
                    "middle" => Button::Middle,
                    _ => Button::Left,
                };
                let held: Vec<u16> = say("holding")
                    .to_lowercase()
                    .split(['+', ' '])
                    .filter_map(|k| match k {
                        "ctrl" | "control" => Some(0x11),
                        "shift" => Some(0x10),
                        "alt" => Some(0x12),
                        _ => None,
                    })
                    .collect();
                let times = args["times"].as_u64().unwrap_or(1).clamp(1, 3) as u32;
                let only_points = say("button") == "none";
                let steps = if only_points {
                    vec![Step::Move(p)]
                } else {
                    pointer::click_steps(p, button, times, &held)
                };
                point(w, over, steps, p, halt).await?;
                if only_points {
                    "Pointed there.".into()
                } else {
                    "Clicked.".into()
                }
            }
            "drag" => {
                let ((a, w), (b, over)) =
                    (self.at(args, "x", "y")?, self.at(args, "to_x", "to_y")?);
                let (w, under) = self.reach(w).await?;
                let steps =
                    pointer::drag_steps(a, b, Button::Left, &[], Duration::from_millis(150));
                blocking(halt, move || {
                    pointer::travel(a, halt)?;
                    pointer::gesture(w, &[over, under], &steps, halt)
                })
                .await?;
                "Dragged.".into()
            }
            "scroll" => {
                let (p, w) = self.at(args, "x", "y")?;
                let (w, over) = self.reach(w).await?;
                let on = yes("until_they_speak");
                let n = if on {
                    Some(1)
                } else {
                    args["notches"].as_i64()
                };
                let n = n.unwrap_or(5).clamp(1, 30) as i32 * 120;
                let (vertical, horizontal) = match say("direction").as_str() {
                    "up" => (n, 0),
                    "left" => (0, -n),
                    "right" => (0, n),
                    _ => (-n, 0),
                };
                let steps = vec![
                    Step::Move(p),
                    Step::Wheel {
                        vertical,
                        horizontal,
                    },
                ];
                if on {
                    self.scroll_on(w, over, steps, p, halt).await?
                } else {
                    point(w, over, steps, p, halt).await?;
                    "Scrolled.".into()
                }
            }
            "type" => {
                let text = args["text"].as_str().unwrap_or_default().to_owned();
                let enter = yes("enter");
                let replace = match say("into").as_str() {
                    "an empty field" | "text that stays, at the cursor" => false,
                    s if s.contains("in place of") => true,
                    _ => return Err("into must be one of its three choices".into()),
                };
                if args["x"].is_number() {
                    let (p, w) = self.at(args, "x", "y")?;
                    let (w, over) = self.reach(w).await?;
                    point(
                        w,
                        over,
                        pointer::click_steps(p, Button::Left, 1, &[]),
                        p,
                        halt,
                    )
                    .await?;
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                let w = self.front()?;
                blocking(halt, move || {
                    let key =
                        |k: &str| input::press(w, Chord::press(k).expect("a known key"), halt);
                    if replace {
                        key("Ctrl+A")?;
                    }
                    input::type_text(w, &text, halt)?;
                    if enter {
                        key("Enter")?;
                    }
                    Ok(())
                })
                .await?;
                "Typed.".into()
            }
            "press" => {
                let keys = one_by_one(&say("keys"));
                let chords: Vec<Chord> = keys
                    .split_whitespace()
                    .map(Chord::press)
                    .collect::<Result<_, _>>()
                    .map_err(|e| e.to_string())?;
                for c in chords {
                    // A key can bring another window to the front.
                    let w = self.front()?;
                    blocking(halt, move || input::press(w, c, halt)).await?;
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                format!("Pressed {keys}.")
            }
            "open" => {
                slow = true;
                let what = say("what");
                self.open(&what).await?;
                format!("Asked Windows to open {what}.")
            }
            "switch" => {
                let wanted = say("window").to_lowercase();
                let open = buddy_win::display::app_windows();
                let w = open
                    .iter()
                    .filter(|w| !self.eyes.is_private(w) && !wanted.is_empty())
                    .find(|w| self.title(w).to_lowercase().contains(&wanted))
                    .ok_or("no open window has that in its title")?;
                self.eyes.bring_to_front(w.handle).await?;
                "Switched.".into()
            }
            "look" => {
                let s = args["seconds"].as_f64().unwrap_or(0.0).clamp(0.0, 20.0);
                self.wait(Duration::from_secs_f64(s), halt).await?;
                return self.scene("This is the screen now.").await;
            }
            _ => return Err(format!("there is no tool called {name}")),
        };
        let mut scene = self.after(&before, &did, slow).await?;
        let note = self.came_and_went(&windows, name == "click");
        scene.facts = scene.facts.replacen('\n', &format!("{note}\n"), 1);
        Ok(scene)
    }

    async fn open(&self, what: &str) -> Result<(), String> {
        let what = what.to_owned();
        let work = move || {
            let path = std::path::Path::new(&what);
            if path.is_absolute() {
                return if path.exists() {
                    buddy_win::apps::shell_open(&what)
                } else {
                    Err("there is nothing at that path".into())
                };
            }
            let apps = buddy_win::apps::list()?;
            if let Some(app) = buddy_win::apps::find(&apps, &what) {
                return buddy_win::apps::launch(app);
            }
            let address = what
                .strip_prefix("https://")
                .or(what.strip_prefix("http://"));
            let site = address.unwrap_or(&what);
            let host = site.split(['/', '?', '#']).next().unwrap_or_default();
            if !host.contains(char::is_whitespace) && (address.is_some() || host.contains('.')) {
                return buddy_win::apps::shell_open(&if address.is_some() {
                    what.clone()
                } else {
                    format!("https://{what}")
                });
            }
            // Windows' own address for a page of its settings.
            if what.starts_with("ms-settings:") && !what.contains(char::is_whitespace) {
                return buddy_win::apps::shell_open(&what);
            }
            // A name heard slightly wrong is close to the right one.
            let mut near: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
            near.sort_by_key(|n| apart(&what, n));
            near.truncate(5);
            Err(format!(
                "no app on this PC is called \"{what}\". The closest names here: {}. If none of \
                 them is the one, it isn't installed: tell the person so before you use anything \
                 else in its place",
                near.join(", ")
            ))
        };
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Runs keyboard or mouse work off the async threads: it sleeps in between.
/// When the person takes the mouse or keyboard it is theirs: nothing goes on
/// until they have let go of it for a moment.
async fn blocking(
    halt: Mark,
    f: impl FnOnce() -> Result<(), buddy_win::InputError> + Send + 'static,
) -> Result<(), String> {
    use buddy_win::InputError::{PersonActive, TookOver};
    let ran = tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?;
    if matches!(ran, Err(TookOver | PersonActive { .. })) {
        while !halt.stopped() && buddy_win::presence::idle() < Duration::from_millis(2500) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        return Err(
            "the person took the mouse or keyboard and has just let go. See what they \
                    did; go on only if it still makes sense"
                .into(),
        );
    }
    ran.map_err(|e| e.to_string())
}

async fn point(
    w: Handle,
    over: Handle,
    steps: Vec<Step>,
    at: Point,
    halt: Mark,
) -> Result<(), String> {
    blocking(halt, move || {
        pointer::travel(at, halt)?;
        pointer::gesture(w, &[over], &steps, halt)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey screen with white boxes, given in places of 0 to 1000.
    fn screen(boxes: &[Rect]) -> Frame {
        let (w, h) = (1366usize, 768usize);
        let mut bgra = vec![90; w * h * 4];
        for b in boxes {
            let on = |v: i32, size: usize| v as usize * size / 1000;
            for y in on(b.y, h)..on(b.y + b.h, h) {
                bgra[(y * w + on(b.x, w)) * 4..(y * w + on(b.x + b.w, w)) * 4].fill(250);
            }
        }
        Frame {
            width: w as u32,
            height: h as u32,
            bgra,
            ..Frame::default()
        }
    }

    #[test]
    fn a_page_that_came_late_is_noticed_and_a_small_change_is_not() {
        let before = screen(&[]);
        let page = screen(&[Rect::new(200, 100, 700, 800)]);
        let hint = screen(&[Rect::new(400, 480, 100, 40)]);
        assert!(moved_on(&before, &page, Some((420.0, 840.0))));
        assert!(moved_on(&before, &page, None), "no place needed");
        assert!(!moved_on(&before, &before, Some((420.0, 840.0))));
        assert!(!moved_on(&before, &hint, Some((450.0, 500.0))), "a hint");
        // Something else moves, such as a video: the place itself is as it was.
        assert!(!moved_on(&before, &page, Some((50.0, 300.0))));
        // At the very edge there is less to compare, and nothing breaks.
        assert!(!moved_on(&before, &page, Some((1000.0, 1000.0))));
    }

    #[test]
    fn shortcuts_are_read_however_they_are_written() {
        assert_eq!(one_by_one("win i"), "win+i");
        assert_eq!(one_by_one("Ctrl + Shift + S"), "Ctrl+Shift+S");
        assert_eq!(one_by_one("Ctrl+A Delete"), "Ctrl+A Delete");
        assert_eq!(one_by_one("Tab Tab Enter"), "Tab Tab Enter");
    }
}
