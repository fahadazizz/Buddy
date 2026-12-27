//! The bar's controls: buttons, switches, sliders, text boxes, lists. Each is
//! one call that draws the control and says what the person just did with it.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use buddy_win::canvas::{Area, Canvas, Color, Style};
use buddy_win::panel::{Cursor, Input, Typed};

use crate::theme::*;

pub type Id = u64;

pub fn id(of: impl Hash) -> Id {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

/// Keys the controls know, by virtual-key code.
mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
    pub const ESCAPE: u16 = 0x1B;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const DELETE: u16 = 0x2E;
}

/// The caret and selection of a text box, as byte positions in its text.
#[derive(Debug, Clone, Default)]
struct Edit {
    caret: usize,
    anchor: usize,
    scroll: f32,
}

/// A list open over everything else.
#[derive(Debug, Clone)]
struct Popup {
    owner: Id,
    under: Area,
    items: Vec<String>,
    current: Option<usize>,
    /// Moved to with the arrow keys.
    marked: Option<usize>,
}

/// What the controls remember between pictures.
#[derive(Debug, Default)]
pub struct Kept {
    values: HashMap<Id, f32>,
    edits: HashMap<Id, Edit>,
    scrolls: HashMap<Id, (f32, f32)>,
    /// The control the mouse button went down on.
    active: Option<Id>,
    pub focus: Option<Id>,
    /// The text box that just lost the keyboard.
    blurred: Option<Id>,
    popup: Option<Popup>,
    popup_area: Option<Area>,
    picked: Option<(Id, usize)>,
    typed_at: Option<Instant>,
}

impl Kept {
    pub fn close_popup(&mut self) {
        self.popup = None;
        self.popup_area = None;
    }
    pub fn popup_area(&self) -> Option<Area> {
        self.popup_area
    }
    pub fn busy(&self) -> bool {
        self.focus.is_some() || self.active.is_some() || self.popup.is_some()
    }
    pub fn blur(&mut self) {
        self.blurred = self.focus.take();
        self.close_popup();
    }
}

/// What happened in a text box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edited {
    pub changed: bool,
    /// Enter.
    pub entered: bool,
    /// The person went on to something else.
    pub left: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Main,
    Quiet,
    Danger,
}

/// One picture being drawn.
#[derive(Debug)]
pub struct Ui<'a> {
    pub c: &'a mut Canvas,
    pub i: &'a Input,
    pub k: &'a mut Kept,
    pub now: Instant,
    dt: f32,
    /// How visible everything drawn now is.
    pub fade: f32,
    clips: Vec<Area>,
    /// The mouse is above the open list: nothing under it takes it.
    in_popup: bool,
    focus_taken: bool,
    /// Something is still moving: draw again soon.
    pub moving: bool,
    pub cursor: Cursor,
    pub caret: Option<(f32, f32)>,
}

impl<'a> Ui<'a> {
    pub fn new(
        c: &'a mut Canvas,
        i: &'a Input,
        k: &'a mut Kept,
        now: Instant,
        since: Duration,
    ) -> Self {
        Self {
            c,
            i,
            k,
            now,
            dt: since.as_secs_f32().min(0.1),
            fade: 1.0,
            clips: Vec::new(),
            in_popup: false,
            focus_taken: false,
            moving: false,
            cursor: Cursor::Arrow,
            caret: None,
        }
    }

    /// A value on its way to `to`, about `seconds` long.
    pub fn ease(&mut self, key: Id, to: f32, seconds: f32) -> f32 {
        let v = self.k.values.entry(key).or_insert(to);
        let step = 1.0 - (-self.dt * 4.0 / seconds.max(0.01)).exp();
        *v += (to - *v) * step;
        if (to - *v).abs() < 0.002 * to.abs().max(1.0) {
            *v = to;
        } else {
            self.moving = true;
        }
        *v
    }

    // ---- drawing, as visible as `fade` says

    pub fn fill(&self, a: Area, r: f32, c: Color) {
        self.c.fill(a, r, c.fade(self.fade));
    }
    pub fn outline(&self, a: Area, r: f32, c: Color) {
        self.c.outline(a, r, 1.0, c.fade(self.fade));
    }
    pub fn text(&mut self, t: &str, a: Area, s: Style, c: Color) {
        self.c.text(t, a, s, c.fade(self.fade));
    }
    pub fn label(&mut self, t: &str, a: Area, align: f32, s: Style, c: Color) {
        self.c.label(t, a, align, s, c.fade(self.fade));
    }
    /// Text over several lines; returns its height.
    pub fn paragraph(&mut self, t: &str, x: f32, y: f32, w: f32, s: Style, c: Color) -> f32 {
        let s = s.wrapped();
        let h = self.c.measure(t, s, w).1;
        self.text(t, Area::new(x, y, w, h + 2.0), s, c);
        h
    }

    pub fn clip(&mut self, a: Area) {
        let a = self.clips.last().map_or(a, |c| c.overlap(a));
        self.clips.push(a);
        self.c.clip(a);
    }
    pub fn unclip(&mut self) {
        self.clips.pop();
        self.c.unclip();
    }

    // ---- the mouse

    pub fn over(&self, a: Area) -> bool {
        self.i.mouse.is_some_and(|m| {
            a.holds(m)
                && self.clips.last().is_none_or(|c| c.holds(m))
                && (self.in_popup || self.k.popup_area.is_none_or(|p| !p.holds(m)))
        })
    }

    /// Whether the person just clicked `a`: pressed and let go on it.
    pub fn click(&mut self, key: Id, a: Area) -> bool {
        let over = self.over(a);
        if over && self.i.pressed {
            self.k.active = Some(key);
        }
        if over && self.k.active.is_none_or(|k| k == key) {
            self.cursor = Cursor::Hand;
        }
        over && self.i.released && self.k.active == Some(key)
    }

    fn held(&self, key: Id) -> bool {
        self.i.down && self.k.active == Some(key)
    }

    /// Whether `a` is lit: over it, and nothing else is held.
    fn lit(&self, key: Id, a: Area) -> bool {
        self.over(a) && self.k.active.is_none_or(|k| k == key)
    }

    // ---- controls

    pub fn icon(&mut self, glyph: &str, a: Area, size: f32, c: Color) {
        self.label(glyph, a, 0.5, Style::icon(size), c);
    }

    /// A round button with a symbol.
    pub fn icon_button(&mut self, key: Id, a: Area, glyph: &str, c: Color) -> bool {
        let clicked = self.click(key, a);
        let lit = self.lit(key, a);
        let t = self.ease(key, if lit { 1.0 } else { 0.0 }, 0.15);
        self.fill(a, a.h / 2.0, WHITE.fade(0.10 * t));
        let c = MUTED.mix(c, 0.35 + 0.65 * t);
        self.icon(glyph, a, a.h * 0.46, c);
        clicked
    }

    pub fn button(&mut self, key: Id, a: Area, text: &str, kind: Kind) -> bool {
        let clicked = self.click(key, a);
        let lit = self.lit(key, a);
        let t = self.ease(key, if lit { 1.0 } else { 0.0 }, 0.15);
        let (face, ink) = match kind {
            Kind::Main => (ACCENT.mix(WHITE, 0.12 * t), INK_ON_ACCENT),
            Kind::Quiet => (WHITE.fade(0.08 + 0.07 * t), TEXT),
            Kind::Danger => (RED.fade(0.16 + 0.14 * t), RED.mix(WHITE, 0.35)),
        };
        let a = if self.held(key) { a.inset(0.5, 0.5) } else { a };
        self.fill(a, 8.0, face);
        self.label(text, a.inset(8.0, 0.0), 0.5, BODY.weight(600), ink);
        clicked
    }

    /// How wide a button with this text wants to be.
    pub fn button_width(&mut self, text: &str) -> f32 {
        self.c.measure(text, BODY.weight(600), 1000.0).0 + 28.0
    }

    /// Words that act like a link.
    pub fn link(&mut self, key: Id, x: f32, y: f32, text: &str) -> bool {
        let w = self.c.measure(text, SMALL, 1000.0).0;
        let a = Area::new(x, y, w, 18.0);
        let clicked = self.click(key, a);
        let c = if self.lit(key, a) {
            ACCENT.mix(WHITE, 0.35)
        } else {
            ACCENT
        };
        self.label(text, a, 0.0, SMALL, c);
        clicked
    }

    pub fn switch(&mut self, key: Id, right: f32, y: f32, on: bool) -> bool {
        let a = Area::new(right - 40.0, y, 40.0, 22.0);
        let clicked = self.click(key, a);
        let t = self.ease(key, if on { 1.0 } else { 0.0 }, 0.18);
        self.fill(a, 11.0, WHITE.fade(0.14).mix(ACCENT, t));
        self.c.dot(
            a.x + 11.0 + 18.0 * t,
            a.y + 11.0,
            8.0,
            WHITE.fade(self.fade * (0.75 + 0.25 * t)),
        );
        clicked
    }

    /// A few choices side by side; returns the one just picked.
    pub fn choices(&mut self, key: Id, a: Area, names: &[&str], now: usize) -> Option<usize> {
        self.fill(a, 8.0, WHITE.fade(0.06));
        let w = (a.w - 4.0) / names.len().max(1) as f32;
        let at = self.ease(key, now as f32, 0.2);
        self.fill(
            Area::new(a.x + 2.0 + w * at, a.y + 2.0, w, a.h - 4.0),
            6.0,
            WHITE.fade(0.15),
        );
        let mut picked = None;
        for (i, n) in names.iter().enumerate() {
            let part = Area::new(a.x + 2.0 + w * i as f32, a.y, w, a.h);
            if self.click(id((key, i)), part) && i != now {
                picked = Some(i);
            }
            self.label(
                n,
                part.inset(4.0, 0.0),
                0.5,
                BODY.weight(if i == now { 600 } else { 400 }),
                if i == now { TEXT } else { MUTED },
            );
        }
        picked
    }

    /// A slider; true once the person lets go with another value.
    pub fn slider(&mut self, key: Id, a: Area, v: &mut u32, from: u32, to: u32, step: u32) -> bool {
        let hit = a.inset(-6.0, -4.0);
        let done = self.i.released && self.k.active == Some(key);
        if self.over(hit) && self.i.pressed {
            self.k.active = Some(key);
        }
        if self.lit(key, hit) {
            self.cursor = Cursor::Hand;
        }
        if (self.held(key) || done)
            && let Some((x, _)) = self.i.mouse
        {
            let t = ((x - a.x) / a.w).clamp(0.0, 1.0);
            let raw = from as f32 + t * (to - from) as f32;
            *v = ((raw / step as f32).round() as u32 * step).clamp(from, to);
        }
        let t = (*v - from) as f32 / (to - from) as f32;
        let y = a.y + a.h / 2.0;
        self.fill(Area::new(a.x, y - 2.0, a.w, 4.0), 2.0, WHITE.fade(0.14));
        self.fill(Area::new(a.x, y - 2.0, a.w * t, 4.0), 2.0, ACCENT);
        let lit = self.lit(key, hit);
        let big = self.ease(key, if lit { 1.0 } else { 0.0 }, 0.15);
        self.c
            .dot(a.x + a.w * t, y, 7.0 + big, WHITE.fade(self.fade));
        done
    }

    /// A closed list showing its current choice; returns a new one.
    pub fn select(
        &mut self,
        key: Id,
        a: Area,
        items: &[String],
        current: Option<usize>,
        none: &str,
    ) -> Option<usize> {
        let open = self.k.popup.as_ref().is_some_and(|p| p.owner == key);
        if self.click(key, a) {
            if open {
                self.k.close_popup();
            } else {
                self.k.blur();
                self.open(key, a, items.to_vec(), current);
            }
        }
        self.field_face(key, a, open);
        let shown = current
            .and_then(|i| items.get(i))
            .map_or(none, String::as_str);
        self.label(
            shown,
            Area::new(a.x + 10.0, a.y, a.w - 34.0, a.h),
            0.0,
            BODY,
            if current.is_some() { TEXT } else { MUTED },
        );
        self.icon(
            CHEVRON_DOWN,
            Area::new(a.right() - 28.0, a.y, 24.0, a.h),
            10.0,
            MUTED,
        );
        let picked = self.picked(key);
        if picked.is_some() {
            self.k.close_popup();
        }
        picked
    }

    fn open(&mut self, owner: Id, under: Area, items: Vec<String>, current: Option<usize>) {
        self.k.scrolls.remove(&id((owner, "list")));
        self.k.popup = Some(Popup {
            owner,
            under,
            items,
            current,
            marked: None,
        });
    }

    fn picked(&mut self, key: Id) -> Option<usize> {
        match self.k.picked {
            Some((k, i)) if k == key => {
                self.k.picked = None;
                Some(i)
            }
            _ => None,
        }
    }

    fn field_face(&mut self, key: Id, a: Area, on: bool) {
        let lit = self.lit(key, a);
        let t = self.ease(
            id((key, "face")),
            if on {
                1.0
            } else if lit {
                0.4
            } else {
                0.0
            },
            0.15,
        );
        self.fill(a, 8.0, WHITE.fade(0.06 + 0.03 * t));
        self.outline(a, 8.0, WHITE.fade(0.10).mix(ACCENT, t));
    }

    /// A one-line text box. `hidden` shows dots (a key, a password).
    pub fn field(
        &mut self,
        key: Id,
        a: Area,
        text: &mut String,
        hint: &str,
        hidden: bool,
    ) -> Edited {
        self.field_in(key, a, text, hint, hidden, true)
    }

    /// The same, without a box around it when `boxed` is false.
    pub fn field_in(
        &mut self,
        key: Id,
        a: Area,
        text: &mut String,
        hint: &str,
        hidden: bool,
        boxed: bool,
    ) -> Edited {
        let mut out = Edited {
            left: self.k.blurred == Some(key),
            ..Edited::default()
        };
        if out.left {
            self.k.blurred = None;
        }
        let pad = if boxed { 10.0 } else { 0.0 };
        let inner = a.inset(pad, 0.0);
        let mut e = self.k.edits.remove(&key).unwrap_or_default();
        e.caret = snap(text, e.caret);
        e.anchor = snap(text, e.anchor);
        let shown = |t: &str| {
            if hidden {
                "•".repeat(t.chars().count())
            } else {
                t.to_owned()
            }
        };
        // Positions in what is shown, and back.
        let units = |t: &str, at: usize| {
            if hidden {
                t[..at].chars().count()
            } else {
                t[..at].encode_utf16().count()
            }
        };
        let bytes = |t: &str, n: usize| {
            let mut left = n;
            t.char_indices()
                .find(|(_, c)| {
                    let w = if hidden { 1 } else { c.len_utf16() };
                    if left < w {
                        return true;
                    }
                    left -= w;
                    false
                })
                .map_or(t.len(), |(i, _)| i)
        };

        let over = self.over(a);
        if over && self.k.active.is_none_or(|k| k == key) {
            self.cursor = Cursor::Text;
        }
        if over && self.i.pressed {
            if self.k.focus != Some(key) {
                self.k.blurred = self.k.focus.replace(key);
            }
            self.focus_taken = true;
            self.k.active = Some(key);
            self.k.typed_at = Some(self.now);
        }
        let focused = self.k.focus == Some(key);
        if self.k.active == Some(key)
            && self.i.down
            && let Some((x, _)) = self.i.mouse
        {
            let at = self
                .c
                .position_at(&shown(text), BODY, x - inner.x + e.scroll);
            e.caret = bytes(text, at);
            if self.i.pressed {
                e.anchor = e.caret;
            }
        }

        if focused {
            for t in self.i.typed.clone() {
                let before = text.len();
                self.type_into(text, &mut e, t, hidden, &mut out);
                out.changed |= text.len() != before;
                self.k.typed_at = Some(self.now);
            }
        }

        // Keep the caret in sight.
        let what = shown(text);
        let cx = self.c.x_of(&what, BODY, units(text, e.caret));
        if focused {
            e.scroll = e.scroll.clamp((cx - inner.w + 2.0).max(0.0), cx.max(0.0));
        } else {
            e.scroll = 0.0;
        }

        if boxed {
            self.field_face(key, a, focused);
        }
        self.clip(Area::new(inner.x - 1.0, a.y, inner.w + 2.0, a.h));
        let h = 18.0;
        let y = a.y + (a.h - h) / 2.0;
        if focused && e.caret != e.anchor {
            let (from, to) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
            let x0 = self.c.x_of(&what, BODY, units(text, from));
            let x1 = self.c.x_of(&what, BODY, units(text, to));
            self.fill(
                Area::new(inner.x + x0 - e.scroll, y, x1 - x0, h),
                2.0,
                ACCENT.fade(0.45),
            );
        }
        if text.is_empty() {
            self.label(hint, inner, 0.0, BODY, FAINT);
        } else {
            let w = if focused { 1.0e4 } else { inner.w };
            self.label(
                &what,
                Area::new(inner.x - e.scroll, a.y, w, a.h),
                0.0,
                BODY,
                TEXT,
            );
        }
        if focused {
            let since = self
                .k
                .typed_at
                .map_or(0.0, |t| self.now.duration_since(t).as_secs_f32());
            if since % 1.06 < 0.53 {
                self.fill(Area::new(inner.x + cx - e.scroll, y, 1.5, h), 0.0, TEXT);
            }
            self.caret = Some((inner.x + cx - e.scroll, y));
        }
        self.unclip();
        self.k.edits.insert(key, e);
        out
    }

    fn type_into(
        &mut self,
        text: &mut String,
        e: &mut Edit,
        t: Typed,
        hidden: bool,
        out: &mut Edited,
    ) {
        let (from, to) = (e.caret.min(e.anchor), e.caret.max(e.anchor));
        let put = |text: &mut String, e: &mut Edit, s: &str| {
            text.replace_range(from..to, s);
            e.caret = from + s.len();
            e.anchor = e.caret;
        };
        match t {
            Typed::Char(c) => put(text, e, c.encode_utf8(&mut [0; 4])),
            Typed::Key { vk, ctrl, shift } => {
                let word = |t: &str, at: usize, back: bool| {
                    if hidden {
                        return if back { 0 } else { t.len() };
                    }
                    if back {
                        let s = t[..at].trim_end();
                        s.rfind(char::is_whitespace)
                            .map_or(0, |i| i + s[i..].chars().next().map_or(1, char::len_utf8))
                    } else {
                        let rest = &t[at..];
                        let skip = rest.len() - rest.trim_start().len();
                        rest[skip..]
                            .find(char::is_whitespace)
                            .map_or(t.len(), |i| at + skip + i)
                    }
                };
                let prev =
                    |t: &str, at: usize| t[..at].char_indices().next_back().map_or(0, |(i, _)| i);
                let next =
                    |t: &str, at: usize| t[at..].chars().next().map_or(at, |c| at + c.len_utf8());
                let go = |e: &mut Edit, at: usize| {
                    e.caret = at;
                    if !shift {
                        e.anchor = at;
                    }
                };
                match vk {
                    vk::LEFT if from != to && !shift => go(e, from),
                    vk::RIGHT if from != to && !shift => go(e, to),
                    vk::LEFT if ctrl => go(e, word(text, e.caret, true)),
                    vk::RIGHT if ctrl => go(e, word(text, e.caret, false)),
                    vk::LEFT => go(e, prev(text, e.caret)),
                    vk::RIGHT => go(e, next(text, e.caret)),
                    vk::HOME => go(e, 0),
                    vk::END => go(e, text.len()),
                    vk::BACK | vk::DELETE if from != to => put(text, e, ""),
                    vk::BACK => {
                        let at = if ctrl {
                            word(text, e.caret, true)
                        } else {
                            prev(text, e.caret)
                        };
                        text.replace_range(at..e.caret, "");
                        e.caret = at;
                        e.anchor = at;
                    }
                    vk::DELETE => {
                        let at = if ctrl {
                            word(text, e.caret, false)
                        } else {
                            next(text, e.caret)
                        };
                        text.replace_range(e.caret..at, "");
                    }
                    vk::RETURN => out.entered = true,
                    vk::ESCAPE | vk::TAB => {
                        self.k.focus = None;
                        out.left = true;
                    }
                    0x41 if ctrl => {
                        e.anchor = 0;
                        e.caret = text.len();
                    }
                    // Hidden text is never copied out.
                    0x43 | 0x58 if ctrl && from != to && !hidden => {
                        buddy_win::panel::set_clipboard_text(&text[from..to]);
                        if vk == 0x58 {
                            put(text, e, "");
                        }
                    }
                    0x56 if ctrl => {
                        if let Some(t) = buddy_win::panel::clipboard_text() {
                            let line: String = t
                                .trim()
                                .chars()
                                .map(|c| if c.is_control() { ' ' } else { c })
                                .collect();
                            put(text, e, &line);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// A text box that offers `all` as it is typed in: what holds the words
    /// typed so far.
    pub fn suggest(
        &mut self,
        key: Id,
        a: Area,
        text: &mut String,
        hint: &str,
        all: &[String],
    ) -> Edited {
        let was = self.k.focus == Some(key);
        let mut e = self.field(key, a, text, hint, false);
        let now = self.k.focus == Some(key);
        let owned = self.k.popup.as_ref().is_some_and(|p| p.owner == key);
        if now && (!was || e.changed || (!owned && self.i.pressed)) && !all.is_empty() {
            // The whole list first; the words typed narrow it.
            let words: Vec<String> = if e.changed {
                text.to_lowercase()
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            } else {
                Vec::new()
            };
            let items: Vec<String> = all
                .iter()
                .filter(|m| {
                    let m = m.to_lowercase();
                    words.iter().all(|w| m.contains(w.as_str()))
                })
                .cloned()
                .collect();
            let current = items.iter().position(|m| m == text);
            if items.is_empty() {
                self.k.close_popup();
            } else {
                self.open(key, a, items, current);
            }
        } else if !now && owned {
            self.k.close_popup();
        }
        if e.entered {
            // Enter takes the one the arrow keys moved to.
            match self.k.popup.as_ref().and_then(|p| p.marked) {
                Some(m) => self.k.picked = Some((key, m)),
                None => self.k.close_popup(),
            }
        }
        if let Some((k, i)) = self.k.picked
            && k == key
        {
            self.k.picked = None;
            // The list was closed with the pick; its text is what was shown.
            if let Some(t) = self.k.popup.as_ref().and_then(|p| p.items.get(i)) {
                *text = t.clone();
            }
            self.k.close_popup();
            self.k.focus = None;
            e.changed = true;
            e.entered = true;
        }
        e
    }

    // ---- scrolling

    /// Everything until [`scrolled`](Self::scrolled) is inside `a`; returns
    /// how far it is scrolled.
    pub fn scroll(&mut self, key: Id, a: Area) -> f32 {
        let (to, max) = self.k.scrolls.get(&key).copied().unwrap_or_default();
        let mut to = to;
        if self.over(a) && self.i.wheel != 0.0 {
            to -= self.i.wheel * 64.0;
        }
        to = to.clamp(0.0, max);
        self.k.scrolls.insert(key, (to, max));
        let at = self.ease(id((key, "at")), to, 0.18);
        self.clip(a);
        at.round()
    }

    pub fn scrolled(&mut self, key: Id, a: Area, content: f32) {
        self.unclip();
        let max = (content - a.h).max(0.0);
        let (to, _) = self.k.scrolls.get(&key).copied().unwrap_or_default();
        self.k.scrolls.insert(key, (to.min(max), max));
        if max <= 0.0 {
            return;
        }
        let at = self.ease(id((key, "at")), to.min(max), 0.18);
        let h = (a.h * a.h / content).max(28.0);
        let y = a.y + (a.h - h) * (at / max).clamp(0.0, 1.0);
        let bar = Area::new(a.right() - 6.0, y, 4.0, h);
        let grab = id((key, "bar"));
        let hit = Area::new(a.right() - 10.0, a.y, 10.0, a.h);
        if self.over(hit) && self.i.pressed {
            self.k.active = Some(grab);
        }
        if self.held(grab)
            && let Some((_, my)) = self.i.mouse
        {
            let t = ((my - a.y - h / 2.0) / (a.h - h)).clamp(0.0, 1.0);
            self.k.scrolls.insert(key, (t * max, max));
        }
        let lit = self.lit(grab, hit) || self.held(grab);
        let t = self.ease(id((key, "lit")), if lit { 1.0 } else { 0.0 }, 0.2);
        self.fill(bar, 2.0, WHITE.fade(0.16 + 0.2 * t));
    }

    // ---- the open list, and the end of the picture

    /// Draws the open list over everything (`within`: where it may be) and
    /// settles what was pressed.
    pub fn finish(&mut self, within: Area) {
        self.fade = 1.0;
        let mut close = false;
        if let Some(mut p) = self.k.popup.take() {
            let row = 30.0;
            let h = (p.items.len() as f32 * row + 8.0).min(8.0 + row * 8.0);
            let below = p.under.bottom() + 4.0;
            let y = if below + h <= within.bottom() {
                below
            } else {
                (p.under.y - 4.0 - h).max(within.y)
            };
            let a = Area::new(p.under.x, y, p.under.w, h);
            self.in_popup = true;
            for t in &self.i.typed {
                if let Typed::Key { vk, .. } = t {
                    let n = p.items.len();
                    match *vk {
                        vk::DOWN => p.marked = Some(p.marked.map_or(0, |m| (m + 1) % n)),
                        vk::UP => p.marked = Some(p.marked.map_or(n - 1, |m| (m + n - 1) % n)),
                        vk::RETURN => {
                            if let Some(m) = p.marked {
                                self.k.picked = Some((p.owner, m));
                            }
                        }
                        vk::ESCAPE => close = true,
                        _ => {}
                    }
                }
            }
            self.c.shadow(a, 10.0, 14.0, 0.5);
            self.fill(a, 10.0, RAISED);
            self.outline(a, 10.0, WHITE.fade(0.12));
            let inner = a.inset(4.0, 4.0);
            let key = id((p.owner, "list"));
            let off = self.scroll(key, inner);
            for (i, item) in p.items.iter().enumerate() {
                let r = Area::new(inner.x, inner.y + i as f32 * row - off, inner.w, row);
                if r.bottom() < inner.y || r.y > inner.bottom() {
                    continue;
                }
                let over = self.over(r);
                if over || p.marked == Some(i) {
                    self.fill(r, 6.0, WHITE.fade(0.09));
                }
                if self.click(id((key, i)), r) {
                    self.k.picked = Some((p.owner, i));
                }
                if p.current == Some(i) {
                    self.icon(
                        CHECK,
                        Area::new(r.right() - 28.0, r.y, 22.0, r.h),
                        11.0,
                        ACCENT,
                    );
                }
                self.label(
                    item,
                    Area::new(r.x + 8.0, r.y, r.w - 40.0, r.h),
                    0.0,
                    BODY,
                    TEXT,
                );
            }
            self.scrolled(key, inner, p.items.len() as f32 * row);
            self.in_popup = false;
            let outside = self.i.pressed
                && self
                    .i
                    .mouse
                    .is_some_and(|m| !a.holds(m) && !p.under.holds(m));
            // A pick is handed to its owner with the next picture.
            if self.k.picked.is_some() {
                self.moving = true;
            }
            if close || outside {
                self.k.popup_area = None;
            } else {
                self.k.popup_area = Some(a);
                self.k.popup = Some(p);
            }
            if self.i.pressed && self.i.mouse.is_some_and(|m| a.holds(m)) {
                // Picking from a text box's list keeps its keyboard.
                self.focus_taken = true;
            }
        }
        if self.i.pressed && !self.focus_taken && self.k.focus.is_some() {
            self.k.blurred = self.k.focus.take();
            self.moving = true;
        }
        if self.i.released || !self.i.down {
            self.k.active = None;
        }
    }
}

/// The nearest place at or before `at` where a character begins.
fn snap(t: &str, at: usize) -> usize {
    let mut at = at.min(t.len());
    while !t.is_char_boundary(at) {
        at -= 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text box typed into, one picture per step.
    fn typed(text: &str, steps: Vec<Vec<Typed>>) -> (String, Edited) {
        let mut c = Canvas::new(300.0, 60.0, 1.0).unwrap();
        let mut k = Kept {
            focus: Some(7),
            ..Kept::default()
        };
        let mut t = text.to_owned();
        k.edits.insert(
            7,
            Edit {
                caret: t.len(),
                anchor: t.len(),
                scroll: 0.0,
            },
        );
        let mut last = Edited::default();
        for typed in steps {
            let i = Input {
                typed,
                ..Input::default()
            };
            c.draw(|c| {
                let mut ui = Ui::new(c, &i, &mut k, Instant::now(), Duration::from_millis(16));
                last = ui.field(7, Area::new(0.0, 0.0, 200.0, 30.0), &mut t, "", false);
                ui.finish(Area::new(0.0, 0.0, 300.0, 60.0));
            })
            .unwrap();
        }
        (t, last)
    }

    fn key(vk: u16) -> Typed {
        Typed::Key {
            vk,
            ctrl: false,
            shift: false,
        }
    }

    #[test]
    fn typing_moves_and_erases_by_whole_characters() {
        let (t, e) = typed(
            "naïve",
            vec![
                vec![key(vk::LEFT), key(vk::LEFT), key(vk::BACK)],
                vec![Typed::Char('ï'), Typed::Char('😀')],
                vec![
                    key(vk::BACK),
                    key(vk::END),
                    Typed::Char('!'),
                    key(vk::RETURN),
                ],
            ],
        );
        assert_eq!(t, "naïve!");
        assert!(e.entered && e.changed);
    }

    #[test]
    fn a_selection_is_replaced_by_what_is_typed() {
        let all = Typed::Key {
            vk: 0x41,
            ctrl: true,
            shift: false,
        };
        assert_eq!(typed("old words", vec![vec![all, Typed::Char('x')]]).0, "x");
        let word = Typed::Key {
            vk: vk::BACK,
            ctrl: true,
            shift: false,
        };
        assert_eq!(typed("old words", vec![vec![word]]).0, "old ");
    }

    #[test]
    fn a_click_needs_the_press_and_the_release_on_the_same_control() {
        let mut c = Canvas::new(300.0, 60.0, 1.0).unwrap();
        let mut k = Kept::default();
        let mut go = |mouse, pressed, down, released| {
            let i = Input {
                mouse: Some(mouse),
                pressed,
                down,
                released,
                ..Input::default()
            };
            let mut hit = false;
            c.draw(|c| {
                let mut ui = Ui::new(c, &i, &mut k, Instant::now(), Duration::from_millis(16));
                hit = ui.button(1, Area::new(0.0, 0.0, 50.0, 30.0), "a", Kind::Main);
                ui.finish(Area::new(0.0, 0.0, 300.0, 60.0));
            })
            .unwrap();
            hit
        };
        assert!(!go((10.0, 10.0), true, true, false));
        assert!(go((12.0, 10.0), false, false, true));
        // Pressed elsewhere, let go here.
        go((200.0, 10.0), true, true, false);
        assert!(!go((10.0, 10.0), false, false, true));
    }
}
