//! The bar itself: a small pill that says what Buddy is doing, a card with
//! the text box and the task when the person points at it, and the settings
//! behind the gear.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use buddy_core::config::TalkKey;
use buddy_win::canvas::{Area, Canvas};
use buddy_win::panel::{Input, Output, Pick, View};

use crate::logo;
use crate::settings::Settings;
use crate::theme::*;
use crate::ui::{Kept, Kind, Ui, id};
use crate::{Command, Ending, Shared, State, Task, Voice};

/// The picture, at most.
const WIDTH: f32 = 860.0;
const HEIGHT: f32 = 700.0;
/// Room above the bar and around it, for its shadow.
const TOP: f32 = 8.0;
const AROUND: f32 = 28.0;

const CARD: f32 = 460.0;
const PANEL: (f32, f32) = (780.0, 600.0);

/// Rests the pointer this long before the card opens, and away from it this
/// long before it closes.
const OPEN_AFTER: Duration = Duration::from_millis(140);
const CLOSE_AFTER: Duration = Duration::from_millis(450);
/// A finished task's result stays on the pill this long.
const RESULT_FOR: Duration = Duration::from_secs(12);
const NOTICE_FOR: Duration = Duration::from_secs(7);

static BIRTH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When Buddy last pressed a mouse button.
#[derive(Debug, Clone, Default)]
pub struct Pressed(Arc<AtomicU64>);

impl Pressed {
    pub fn note(&self) {
        self.0
            .store(BIRTH.elapsed().as_millis() as u64 + 1, Ordering::SeqCst);
    }
    fn ago(&self) -> Option<f32> {
        match self.0.load(Ordering::SeqCst) {
            0 => None,
            t => Some((BIRTH.elapsed().as_millis() as u64 + 1).saturating_sub(t) as f32 / 1000.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Pill,
    Card,
    Settings,
}

/// What the orb on the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mood {
    Resting,
    Listening,
    Thinking,
    Speaking,
    Working,
    Asking,
    Good,
    Bad,
}

/// Buddy's bar.
pub struct BarView {
    shared: Shared,
    send: Box<dyn Fn(Command) + Send>,
    kept: Kept,
    shape: Shape,
    settings: Settings,
    ask: String,
    answer: String,
    /// The question the person was last asked: its card opens by itself.
    asked: Option<u64>,
    /// Since when the pointer has been on the bar, or off it.
    on_since: Option<Instant>,
    off_since: Option<Instant>,
    /// Opened by a click or from the icon: stays until the person leaves it
    /// after having been on it.
    pinned: bool,
    /// Moved along the edge: where the pill was grabbed.
    grabbed: Option<(f32, f32, bool)>,
    at: f32,
    drawn: Instant,
    /// The card's height, as last drawn.
    card: f32,
    pressed: Pressed,
    halo: f32,
    /// Yes was clicked by a program, not a person.
    refused: bool,
    /// The gear was clicked; the settings were closed.
    gear: bool,
    close: bool,
    was_focused: bool,
    /// The place in the settings, as last taken over.
    saved_at: f32,
}

impl std::fmt::Debug for BarView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BarView")
            .field("shape", &self.shape)
            .finish()
    }
}

impl BarView {
    pub fn new(shared: Shared, send: Box<dyn Fn(Command) + Send>, pressed: Pressed) -> Self {
        LazyLock::force(&BIRTH);
        let s = shared.now();
        Self {
            at: s.config.bar.position as f32 / 100.0,
            settings: Settings::new(&s.config),
            shared,
            send,
            kept: Kept::default(),
            shape: Shape::Pill,
            ask: String::new(),
            answer: String::new(),
            asked: None,
            on_since: None,
            off_since: None,
            pinned: false,
            grabbed: None,
            drawn: Instant::now(),
            card: 140.0,
            pressed,
            halo: 0.0,
            refused: false,
            gear: false,
            close: false,
            was_focused: false,
            saved_at: s.config.bar.position as f32 / 100.0,
        }
    }

    fn mood(s: &State) -> Mood {
        if s.question.is_some() {
            return Mood::Asking;
        }
        match s.voice {
            Voice::Listening => return Mood::Listening,
            Voice::Speaking => return Mood::Speaking,
            Voice::Thinking if !running(s) => return Mood::Thinking,
            _ => {}
        }
        if let Some(t) = &s.task {
            match &t.ended {
                None if t.thinking || t.checking => return Mood::Thinking,
                None => return Mood::Working,
                Some((e, _, at)) if at.elapsed() < RESULT_FOR => {
                    return match e {
                        Ending::Done => Mood::Good,
                        Ending::NotDone => Mood::Bad,
                        Ending::Stopped => Mood::Resting,
                    };
                }
                Some(_) => {}
            }
        }
        if fresh(s).is_some_and(|n| !n.good) {
            return Mood::Bad;
        }
        if s.learning {
            return Mood::Thinking;
        }
        Mood::Resting
    }

    /// One line for the pill.
    fn line(s: &State) -> String {
        if let Some(q) = &s.question {
            return if q.yes_or_no {
                format!("{}?", q.text.trim_end_matches('?'))
            } else {
                q.text.clone()
            };
        }
        match &s.voice {
            Voice::Listening => return "Listening…".into(),
            Voice::Speaking if !running(s) => return "Speaking…".into(),
            Voice::Thinking if !running(s) => return "Thinking…".into(),
            _ => {}
        }
        if let Some(t) = &s.task {
            match &t.ended {
                None => return now_doing(t),
                Some((Ending::Stopped, ..)) => {}
                Some((_, said, at)) if at.elapsed() < RESULT_FOR => return said.clone(),
                Some(_) => {}
            }
        }
        if let Some(n) = fresh(s) {
            return n.text.clone();
        }
        if s.learning {
            return "Learning from that…".into();
        }
        "Buddy".into()
    }

    /// Opens or closes the card with the person's pointer.
    fn follow(&mut self, s: &State, i: &Input, now: Instant) {
        let on = i.mouse.is_some();
        if on {
            self.off_since = None;
            self.on_since.get_or_insert(now);
        } else {
            self.on_since = None;
            self.off_since.get_or_insert(now);
        }
        match i.pick {
            Some(Pick::Open) => {
                self.shape = Shape::Card;
                self.pinned = true;
                self.kept.focus = Some(ask_id());
            }
            Some(Pick::Settings) => self.open_settings(s),
            Some(Pick::ShowOrHide) => {
                let mut c = s.config.clone();
                c.bar.show = !c.bar.show;
                (self.send)(Command::Save(Box::new(c)));
            }
            Some(Pick::Quit) => (self.send)(Command::Quit),
            None => {}
        }
        let question = s.question.as_ref().map(|q| q.id);
        if question != self.asked {
            self.asked = question;
            self.answer.clear();
            self.refused = false;
            if question.is_some() && self.shape == Shape::Pill {
                self.shape = Shape::Card;
            }
        }
        match self.shape {
            Shape::Pill => {
                let rested = self.on_since.is_some_and(|t| now - t >= OPEN_AFTER);
                if rested && !i.down && self.grabbed.is_none() {
                    self.shape = Shape::Card;
                }
            }
            Shape::Card => {
                if on && self.pinned && !self.kept.busy() {
                    self.pinned = false;
                }
                let left = self.off_since.is_some_and(|t| now - t >= CLOSE_AFTER);
                if left && !self.pinned && !self.kept.busy() && question.is_none() {
                    self.shape = Shape::Pill;
                }
            }
            Shape::Settings => {}
        }
        // The person went to another window: nothing here has the keyboard.
        if self.kept.focus.is_some() && self.was_focused && !i.focused {
            self.kept.blur();
            self.pinned = false;
        }
        self.was_focused = i.focused && self.kept.focus.is_some();
    }

    fn open_settings(&mut self, s: &State) {
        self.shape = Shape::Settings;
        self.kept.blur();
        self.settings.open(&s.config);
        (self.send)(Command::LoadMemories);
    }

    fn close_settings(&mut self) {
        self.shape = Shape::Card;
        self.pinned = false;
        self.kept.blur();
        self.off_since = None;
    }

    /// The pill, dragged along the top edge.
    fn drag(&mut self, s: &State, i: &Input, pill: Area) {
        let Some((x, _)) = i.mouse else {
            if !i.down {
                self.grabbed = None;
            }
            return;
        };
        if i.pressed && i.mouse.is_some_and(|m| pill.holds(m)) {
            self.grabbed = Some((x, self.at, false));
        }
        if let Some((from, _, moved)) = &mut self.grabbed {
            let dx = x - *from;
            *moved |= dx.abs() > 4.0;
            if *moved && i.down && i.screen > 0.0 {
                // The picture moves with the bar, so the pointer stays near
                // where it grabbed it.
                self.at = (self.at + dx / i.screen).clamp(0.08, 0.92);
            }
        }
        if i.released
            && let Some((_, from, moved)) = self.grabbed.take()
        {
            if moved && (self.at - from).abs() > 0.004 {
                let mut c = s.config.clone();
                c.bar.position = (self.at * 100.0).round() as u32;
                (self.send)(Command::Save(Box::new(c)));
            } else if !moved {
                self.shape = Shape::Card;
                self.pinned = true;
            }
        }
    }
}

fn ask_id() -> u64 {
    id("ask")
}

pub(crate) fn running(s: &State) -> bool {
    s.task.as_ref().is_some_and(|t| t.ended.is_none())
}

pub(crate) fn fresh(s: &State) -> Option<&crate::Notice> {
    s.notice.as_ref().filter(|n| n.at.elapsed() < NOTICE_FOR)
}

/// What the task is doing now, in a few words.
fn now_doing(t: &Task) -> String {
    if let Some(n) = &t.note {
        return n.clone();
    }
    if t.checking {
        return "Checking the result…".into();
    }
    if let Some(st) = t.steps.last().filter(|s| s.ok.is_none()) {
        return first_up(&st.what);
    }
    match t.plan.get(t.at) {
        Some(p) => first_up(p),
        None => "Working out how…".into(),
    }
}

fn first_up(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Buddy's logo with its middle at `x`, `y`, `r` to each side: its heart
/// shows the mood.
fn mark(ui: &mut Ui<'_>, x: f32, y: f32, r: f32, mood: Mood) {
    let t = BIRTH.elapsed().as_secs_f32();
    let color = match mood {
        Mood::Resting => None,
        Mood::Speaking => Some(ACCENT),
        Mood::Listening | Mood::Good => Some(GREEN),
        Mood::Thinking | Mood::Working => Some(VIOLET),
        Mood::Asking => Some(AMBER),
        Mood::Bad => Some(RED),
    };
    let wave = |speed: f32| 0.5 + 0.5 * (t * speed * std::f32::consts::TAU).sin();
    // How big the heart is, and how often a ring leaves it.
    let (size, rings) = match mood {
        Mood::Listening => (0.95 + 0.15 * wave(1.6), Some(0.9)),
        Mood::Thinking | Mood::Working => (0.72 + 0.34 * wave(0.9), Some(0.9)),
        Mood::Speaking => (0.8 + 0.35 * wave(2.6), Some(1.4)),
        Mood::Asking => (0.9 + 0.2 * wave(1.1), Some(0.55)),
        Mood::Resting | Mood::Good | Mood::Bad => (1.0, None),
    };
    let (left, top, side) = (x - r, y - r, r * 2.0);
    let (hx, hy, hr) = logo::heart(left, top, side);
    if let (Some(c), Some(often)) = (color, rings) {
        for k in 0..2 {
            let p = (t * often + k as f32 * 0.5).fract();
            ui.c.ring(
                hx,
                hy,
                hr * (1.05 + 1.0 * p),
                1.3,
                c.fade(ui.fade * (1.0 - p) * 0.85),
            );
        }
        ui.moving = true;
    }
    logo::draw(ui.c, left, top, side, logo::Heart { color, size }, ui.fade);
}

/// Something under way, small.
fn busy_dot(ui: &mut Ui<'_>, x: f32, y: f32, r: f32) {
    let t = BIRTH.elapsed().as_secs_f32();
    let n = 8;
    for k in 0..n {
        let a = (k as f32 / n as f32 + t * 0.85) * std::f32::consts::TAU;
        let s = (k + 1) as f32 / n as f32;
        ui.c.dot(
            x + a.cos() * r * 0.92,
            y + a.sin() * r * 0.92,
            r * (0.10 + 0.13 * s),
            VIOLET.fade(ui.fade * (0.15 + 0.85 * s)),
        );
    }
    ui.moving = true;
}

impl View for BarView {
    fn extent(&self) -> (f32, f32) {
        (WIDTH, HEIGHT)
    }

    fn frame(&mut self, i: &Input, canvas: &mut Canvas) -> Output {
        let s = self.shared.now();
        let now = Instant::now();
        let since = now - std::mem::replace(&mut self.drawn, now);
        self.follow(&s, i, now);
        let mood = Self::mood(&s);
        let busy = mood != Mood::Resting;

        // Taken out while drawing, so the controls can use the rest of self.
        let mut kept = std::mem::take(&mut self.kept);
        let mut ui = Ui::new(canvas, i, &mut kept, now, since);

        // Hidden: turned off, or a film or game fills the screen and Buddy
        // has nothing to say. The icon beside the clock still opens it.
        let wanted = self.shape != Shape::Pill || (s.config.bar.show && (busy || !i.fullscreen));
        let opacity = ui.ease(id("opacity"), if wanted { 1.0 } else { 0.0 }, 0.25);

        // The shape on its way to where it is going.
        let line = Self::line(&s);
        let line_w = ui.c.measure(&line, BODY.weight(600), 1000.0).0;
        let pill_w = if busy {
            (line_w + 56.0 + if running(&s) { 34.0 } else { 0.0 }).clamp(120.0, 420.0)
        } else {
            92.0
        };
        let (w, h, r) = match self.shape {
            Shape::Pill => (pill_w, if busy { 34.0 } else { 28.0 }, 17.0),
            Shape::Card => (CARD, self.card, 20.0),
            Shape::Settings => (PANEL.0, PANEL.1, 20.0),
        };
        let w = ui.ease(id("w"), w, 0.22);
        let h = ui.ease(id("h"), h, 0.22);
        let r = ui.ease(id("r"), r, 0.22);
        let body = Area::new((WIDTH - w) / 2.0, TOP, w, h);
        let quiet = ui.ease(
            id("quiet"),
            if self.shape == Shape::Pill && !busy {
                1.0
            } else {
                0.0
            },
            0.3,
        );

        ui.c.shadow(body, r, 8.0 + 16.0 * (h / 200.0).min(1.0), 0.42);
        ui.c.fill(body, r, BASE.fade(1.0 - 0.12 * quiet));
        ui.c.outline(body, r, 1.0, WHITE.fade(0.13));

        // Each content fades in once the shape is near its size.
        let show = |ui: &mut Ui<'_>, name: &str, on: bool| {
            ui.ease(id(("show", name)), if on { 1.0 } else { 0.0 }, 0.16)
        };
        let pill = show(&mut ui, "pill", self.shape == Shape::Pill);
        let card = show(&mut ui, "card", self.shape == Shape::Card);
        let panel = show(&mut ui, "settings", self.shape == Shape::Settings);

        ui.clip(body);
        if pill > 0.01 && self.shape == Shape::Pill {
            ui.fade = pill;
            let mid = body.y + body.h / 2.0;
            mark(
                &mut ui,
                body.x + 19.0,
                mid,
                if busy { 8.0 } else { 7.0 },
                mood,
            );
            let stop = running(&s) && s.question.is_none();
            let right = if stop { 38.0 } else { 14.0 };
            let ink = if busy { TEXT } else { MUTED };
            ui.label(
                &line,
                Area::new(body.x + 36.0, body.y, body.w - 36.0 - right, body.h),
                0.0,
                BODY.weight(600),
                ink,
            );
            if stop {
                let a = Area::new(body.right() - 32.0, mid - 12.0, 24.0, 24.0);
                if ui.icon_button(id("pill stop"), a, STOP, RED) {
                    self.grabbed = None;
                    (self.send)(Command::Stop);
                }
            }
        }
        if card > 0.01 && self.shape == Shape::Card {
            ui.fade = card;
            // Laid out at its full width while the shape grows.
            let full = Area::new((WIDTH - CARD) / 2.0, TOP, CARD, self.card);
            self.card = self.draw_card(&mut ui, &s, full, mood).round();
        }
        if panel > 0.01 && self.shape == Shape::Settings {
            ui.fade = panel;
            let full = Area::new((WIDTH - PANEL.0) / 2.0, TOP, PANEL.0, PANEL.1);
            if self.settings.draw(&mut ui, &s, full, &*self.send) {
                self.close = true;
            }
        }
        ui.unclip();
        ui.finish(Area::new(0.0, TOP, WIDTH, HEIGHT - TOP - 8.0));

        let (moving, cursor, caret) = (ui.moving, ui.cursor, ui.caret);
        self.kept = kept;
        if std::mem::take(&mut self.close) {
            self.close_settings();
        }
        if std::mem::take(&mut self.gear) {
            self.open_settings(&s);
        }
        if self.shape == Shape::Pill {
            self.drag(&s, i, body);
        } else {
            self.grabbed = None;
        }
        if self.grabbed.is_none() {
            // Moved by the settings, or saved.
            let to = s.config.bar.position as f32 / 100.0;
            if i.released || self.saved_at != to {
                self.saved_at = to;
                self.at = to;
            }
        }

        // The halo: while Buddy itself moves the pointer.
        let holding = (running(&s) && s.question.is_none() || s.trying_mouse) && i.buddys_pointer;
        let target = if holding { 1.0 } else { 0.0 };
        self.halo += (target - self.halo) * (since.as_secs_f32() * 9.0).min(1.0);
        if (target - self.halo).abs() < 0.02 {
            self.halo = target;
        }

        let typing = self.kept.focus.is_some();
        let next = if moving || self.halo > 0.0 || self.grabbed.is_some() {
            Duration::from_millis(12)
        } else if typing {
            Duration::from_millis(100)
        } else {
            Duration::from_millis(400)
        };
        Output {
            size: (
                (w + 2.0 * AROUND).min(WIDTH),
                (TOP + h + 2.0 * AROUND).min(HEIGHT),
            ),
            opacity,
            at: self.at,
            hot: if opacity > 0.5 {
                std::iter::once(body)
                    .chain(self.kept.popup_area())
                    .collect()
            } else {
                Vec::new()
            },
            keyboard: typing,
            cursor,
            caret,
            next,
            recorded: s.config.bar.in_recordings,
            halo: self.halo,
        }
    }

    fn halo(&mut self, c: &mut Canvas, side: f32) {
        let m = side / 2.0;
        let t = BIRTH.elapsed().as_secs_f32();
        let b = 0.5 + 0.5 * (t * 4.2).sin();
        c.dot(m, m, 20.0 + 2.0 * b, VIOLET.fade(0.13));
        c.ring(m, m, 20.0 + 2.0 * b, 2.0, VIOLET.fade(0.75));
        if let Some(ago) = self.pressed.ago().filter(|a| *a < 0.45) {
            let p = ago / 0.45;
            c.ring(m, m, 14.0 + 28.0 * p, 3.0, WHITE.fade(0.8 * (1.0 - p)));
        }
    }

    fn icon(&mut self, c: &mut Canvas, side: f32) {
        logo::draw(c, 0.0, 0.0, side, logo::Heart::default(), 1.0);
    }

    fn tip(&self) -> String {
        let s = self.shared.now();
        match Self::line(&s) {
            l if l == "Buddy" => "Buddy".into(),
            l => format!("Buddy: {l}"),
        }
    }
}

impl BarView {
    /// The card; returns the height it needs.
    fn draw_card(&mut self, ui: &mut Ui<'_>, s: &State, a: Area, mood: Mood) -> f32 {
        let (x, w) = (a.x + 18.0, a.w - 36.0);
        let mut y = a.y + 14.0;

        // Who, and what now.
        mark(ui, x + 10.0, y + 14.0, 12.0, mood);
        let head = match (mood, &s.voice) {
            (Mood::Asking, _) => "Buddy needs you".to_owned(),
            (_, Voice::Listening) => "Listening…".into(),
            (_, Voice::Speaking) => "Speaking…".into(),
            _ if running(s) => "Working on it".into(),
            (Mood::Thinking, _) if s.learning => "Learning from that…".into(),
            (Mood::Thinking, _) => "Thinking…".into(),
            _ => "Buddy".into(),
        };
        ui.label(
            &head,
            Area::new(x + 30.0, y, w - 130.0, 28.0),
            0.0,
            HEAD,
            TEXT,
        );
        if ui.icon_button(
            id("gear"),
            Area::new(a.right() - 18.0 - 28.0, y, 28.0, 28.0),
            GEAR,
            TEXT,
        ) {
            self.gear = true;
        }
        if running(s) || matches!(s.voice, Voice::Speaking | Voice::Thinking) {
            let b = Area::new(a.right() - 18.0 - 28.0 - 78.0, y + 1.0, 70.0, 26.0);
            if ui.button(id("stop"), b, "Stop", Kind::Danger) {
                (self.send)(Command::Stop);
            }
        }
        y += 40.0;

        if let Some(q) = &s.question {
            y = self.draw_question(ui, q, x, y, w);
        }

        if let Some(t) = &s.task {
            y = self.draw_task(ui, t, x, y, w, s.question.is_some());
        }

        // Type a task.
        if s.question.is_none() {
            let b = Area::new(x, y, w, 40.0);
            let focused = ui.k.focus == Some(ask_id());
            ui.fill(b, 12.0, WHITE.fade(0.06));
            let lit = ui.ease(id("ask lit"), if focused { 1.0 } else { 0.0 }, 0.15);
            ui.outline(b, 12.0, WHITE.fade(0.10).mix(ACCENT, lit));
            let hint = if running(s) {
                "Buddy is busy; stop it to ask for something else"
            } else {
                "Ask Buddy to do something…"
            };
            let e = ui.field_in(
                ask_id(),
                Area::new(b.x + 14.0, b.y, b.w - 58.0, b.h),
                &mut self.ask,
                hint,
                false,
                false,
            );
            let ready = !self.ask.trim().is_empty() && !running(s);
            let go = Area::new(b.right() - 34.0, b.y + 6.0, 28.0, 28.0);
            let on = ui.ease(id("send on"), if ready { 1.0 } else { 0.0 }, 0.15);
            ui.fill(go, 9.0, WHITE.fade(0.07).mix(ACCENT, on));
            ui.icon(SEND, go, 13.0, FAINT.mix(INK_ON_ACCENT, on));
            let clicked = ready && ui.click(id("send"), go);
            if (clicked || e.entered) && ready {
                (self.send)(Command::Ask(self.ask.trim().to_owned()));
                self.ask.clear();
                ui.k.focus = None;
                self.pinned = false;
            }
            y += 40.0 + 8.0;
        }

        y = self.draw_foot(ui, s, x, y, w);
        y + 12.0 - a.y
    }

    fn draw_question(
        &mut self,
        ui: &mut Ui<'_>,
        q: &crate::Question,
        x: f32,
        y: f32,
        w: f32,
    ) -> f32 {
        let text = if q.yes_or_no {
            format!("{}?", q.text.trim_end_matches('?'))
        } else {
            q.text.clone()
        };
        let th = ui.c.measure(&text, BODY.wrapped(), w - 28.0).1;
        let h = th + 24.0 + 44.0;
        let b = Area::new(x, y, w, h);
        ui.fill(b, 12.0, AMBER.fade(0.09));
        ui.outline(b, 12.0, AMBER.fade(0.35));
        ui.paragraph(&text, b.x + 14.0, b.y + 12.0, w - 28.0, BODY, TEXT);
        let by = b.y + 12.0 + th + 10.0;
        if q.yes_or_no {
            let yes = ui.button(
                id("yes"),
                Area::new(b.x + 14.0, by, 96.0, 32.0),
                "Yes",
                Kind::Main,
            );
            let no = ui.button(
                id("no"),
                Area::new(b.x + 118.0, by, 96.0, 32.0),
                "No",
                Kind::Quiet,
            );
            let w = ui.button_width("Yes, don't ask again");
            let always = !self.refused
                && ui.button(
                    id("always"),
                    Area::new(b.right() - 14.0 - w, by, w, 32.0),
                    "Yes, don't ask again",
                    Kind::Quiet,
                );
            if (yes || always) && ui.i.genuine {
                (self.send)(if always {
                    Command::Always(q.id)
                } else {
                    Command::Answer(q.id, true)
                });
            } else if yes || always {
                // Another program pressed it: a yes is the person's own.
                self.refused = true;
            }
            if no {
                (self.send)(Command::Answer(q.id, false));
            }
            if self.refused {
                ui.label(
                    "Only your own click counts as a yes.",
                    Area::new(b.x + 226.0, by, w - 240.0, 32.0),
                    0.0,
                    SMALL,
                    AMBER,
                );
            }
        } else {
            let f = Area::new(b.x + 14.0, by, w - 28.0 - 84.0, 32.0);
            let e = ui.field(id("answer"), f, &mut self.answer, "Your answer", false);
            let sent = ui.button(
                id("say"),
                Area::new(f.right() + 8.0, by, 76.0, 32.0),
                "Send",
                Kind::Main,
            );
            if (sent || e.entered) && !self.answer.trim().is_empty() {
                (self.send)(Command::Say(q.id, self.answer.trim().to_owned()));
                self.answer.clear();
                ui.k.focus = None;
            }
        }
        y + h + 12.0
    }

    fn draw_task(
        &mut self,
        ui: &mut Ui<'_>,
        t: &Task,
        x: f32,
        mut y: f32,
        w: f32,
        asking: bool,
    ) -> f32 {
        y += ui.paragraph(&clip(&t.goal, 220), x, y, w, BODY.weight(600), TEXT) + 8.0;
        let over = t.ended.is_some();

        // The plan, ticked off as it goes.
        for (n, p) in t.plan.iter().enumerate().take(8) {
            let done = n < t.at || matches!(t.ended, Some((Ending::Done, ..)));
            let here = n == t.at && !over;
            let mark = Area::new(x, y, 18.0, 20.0);
            if done {
                ui.icon(CHECK, mark, 11.0, GREEN);
            } else if here {
                busy_dot(ui, x + 9.0, y + 10.0, 6.0);
            } else {
                ui.c.ring(x + 9.0, y + 10.0, 4.0, 1.3, FAINT.fade(ui.fade));
            }
            ui.label(
                &first_up(p),
                Area::new(x + 26.0, y, w - 26.0, 20.0),
                0.0,
                BODY,
                if here {
                    TEXT
                } else if done {
                    MUTED
                } else {
                    FAINT
                },
            );
            y += 22.0;
        }
        if !t.plan.is_empty() {
            y += 6.0;
        }

        match &t.ended {
            None => {
                // The last things it did, newest last.
                let from = t.steps.len().saturating_sub(if asking { 1 } else { 3 });
                for st in &t.steps[from..] {
                    let (glyph, c) = match st.ok {
                        Some(true) => (CHECK, GREEN),
                        Some(false) => (CLOSE, AMBER),
                        None => ("\u{E76C}", ACCENT),
                    };
                    ui.icon(glyph, Area::new(x, y, 18.0, 18.0), 9.0, c);
                    ui.label(
                        &st.what,
                        Area::new(x + 26.0, y, w - 26.0, 18.0),
                        0.0,
                        SMALL,
                        if st.ok.is_none() { TEXT } else { FAINT },
                    );
                    y += 19.0;
                }
                let secs = t.started.elapsed().as_secs();
                let line = match (&t.note, t.checking, t.thinking) {
                    (Some(n), ..) => n.clone(),
                    (_, true, _) => "Checking the result…".into(),
                    (_, _, true) => "Thinking…".into(),
                    _ => String::new(),
                };
                ui.label(
                    &line,
                    Area::new(x + 26.0, y, w - 90.0, 18.0),
                    0.0,
                    SMALL,
                    MUTED,
                );
                ui.label(
                    &format!("{}:{:02}", secs / 60, secs % 60),
                    Area::new(x, y, w, 18.0),
                    1.0,
                    SMALL,
                    FAINT,
                );
                y += 26.0;
            }
            Some((ending, said, _)) => {
                let (glyph, c) = match ending {
                    Ending::Done => (CHECK, GREEN),
                    Ending::NotDone => (WARN, AMBER),
                    Ending::Stopped => (STOP, MUTED),
                };
                ui.icon(glyph, Area::new(x, y, 18.0, 18.0), 12.0, c);
                y += ui.paragraph(&clip(said, 600), x + 26.0, y, w - 26.0, BODY, TEXT) + 8.0;
                if t.undo {
                    let bw = ui.button_width("Undo") + 18.0;
                    let b = Area::new(x + 26.0, y, bw, 28.0);
                    if ui.button(id("undo"), b, "     Undo", Kind::Quiet) {
                        (self.send)(Command::Undo);
                    }
                    ui.icon(UNDO, Area::new(b.x + 8.0, b.y, 18.0, b.h), 12.0, MUTED);
                    y += 36.0;
                }
                y += 4.0;
            }
        }
        y
    }

    /// The line under the text box: how to talk, or what is in the way.
    fn draw_foot(&mut self, ui: &mut Ui<'_>, s: &State, x: f32, y: f32, w: f32) -> f32 {
        if let Some(n) = fresh(s) {
            let c = if n.good { GREEN } else { AMBER };
            let h = ui.paragraph(&n.text, x + 2.0, y, w - 4.0, SMALL, c);
            return y + h + 4.0;
        }
        let key = match s.config.voice.talk_key {
            TalkKey::RightCtrl => "Right Ctrl",
            TalkKey::RightShift => "Right Shift",
        };
        let (text, link) = match &s.voice {
            Voice::NoKey => (
                "To talk, Buddy needs a free Gemini key.".to_owned(),
                "Add it",
            ),
            Voice::Failed(why) => (format!("No voice: {why}"), "Settings"),
            Voice::Off => ("The voice is off.".into(), "Turn it on"),
            Voice::Reconnecting => ("Reconnecting to Gemini…".into(), ""),
            _ if s.question.is_some() => (format!("Or hold {key} and say it."), ""),
            _ => (format!("Or hold {key} and speak."), ""),
        };
        let tw =
            ui.c.measure(&text, SMALL, 1000.0)
                .0
                .min(w - if link.is_empty() { 4.0 } else { 76.0 });
        ui.label(
            &text,
            Area::new(x + 2.0, y, tw + 2.0, 18.0),
            0.0,
            SMALL,
            FAINT,
        );
        if !link.is_empty() && ui.link(id("foot link"), x + tw + 10.0, y, link) {
            self.settings.show_for(&s.voice);
            self.gear = true;
        }
        y + 20.0
    }
}

pub(crate) fn clip(s: &str, n: usize) -> String {
    if s.chars().count() > n {
        format!("{}…", s.chars().take(n).collect::<String>())
    } else {
        s.to_owned()
    }
}
