//! The settings behind the gear. Every change is saved at once; text once
//! the person is done with it.

use std::collections::HashMap;

use buddy_core::Config;
use buddy_core::config::{Connection, LogLevel, MicProcessing, Motion, TalkKey};
use buddy_win::canvas::Area;
use buddy_win::secret::Secret;

use crate::theme::*;
use crate::ui::{Kind, Ui, id};
use crate::{Command, MemoKind, Place, State, Voice};

/// (service, name, what it is for, where to get a key)
const KEYS: &[(&str, &str, &str, &str)] = &[
    (
        "gemini",
        "Gemini",
        "Free. The AI that hears, sees and works for you",
        "https://aistudio.google.com/apikey",
    ),
    ("openrouter", "OpenRouter", UNUSED, ""),
    ("openai", "OpenAI", UNUSED, ""),
    ("groq", "Groq", UNUSED, ""),
    ("nvidia", "NVIDIA", UNUSED, ""),
    ("custom", "Your own address", UNUSED, ""),
];
const UNUSED: &str = "From an earlier Buddy; not used any more";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    Keys,
    Voice,
    Mouse,
    Memory,
    Safety,
    General,
}

const PAGES: &[(Page, &str, &str)] = &[
    (Page::Keys, KEY, "API key"),
    (Page::Voice, MIC, "Voice"),
    (Page::Mouse, MOUSE, "Mouse"),
    (Page::Memory, BOOK, "Memory"),
    (Page::Safety, SHIELD, "Privacy and safety"),
    (Page::General, INFO, "General"),
];

type Send<'a> = &'a dyn Fn(Command);

/// The settings as the person is changing them.
#[derive(Debug)]
pub struct Settings {
    page: Page,
    /// The settings in force, as last seen, and the person's changes.
    seen: Config,
    refused: u32,
    draft: Config,
    texts: HashMap<&'static str, String>,
    /// The list of models was asked for.
    asked_for: bool,
    replacing: Option<&'static str>,
    /// "Forget everything" was pressed once.
    sure: bool,
}

/// Where the next thing on a page goes.
struct At {
    x: f32,
    y: f32,
    w: f32,
}

impl At {
    fn right(&self) -> f32 {
        self.x + self.w
    }
}

impl Settings {
    pub fn new(c: &Config) -> Self {
        let mut s = Self {
            page: Page::Voice,
            seen: c.clone(),
            refused: 0,
            draft: c.clone(),
            texts: HashMap::new(),
            asked_for: false,
            replacing: None,
            sure: false,
        };
        s.take(c);
        s
    }

    /// Takes over the settings in force.
    fn take(&mut self, c: &Config) {
        self.seen = c.clone();
        self.draft = c.clone();
        for (k, v) in [
            ("voice model", c.voice.model.clone()),
            ("language", c.voice.language.clone()),
            ("stop key", c.hotkeys.stop.to_string()),
        ] {
            self.texts.insert(k, v);
        }
    }

    pub fn open(&mut self, c: &Config) {
        self.take(c);
        self.asked_for = false;
        self.replacing = None;
    }

    /// Opens on what is in the way of the voice.
    pub fn show_for(&mut self, v: &Voice) {
        self.page = match v {
            Voice::NoKey => Page::Keys,
            _ => Page::Voice,
        };
    }

    fn save(&self, send: Send<'_>) {
        send(Command::Save(Box::new(self.draft.clone())));
    }

    /// Draws the settings in `a`; true once the person closes them.
    pub fn draw(&mut self, ui: &mut Ui<'_>, s: &State, a: Area, send: Send<'_>) -> bool {
        if s.config != self.seen || s.refused != self.refused {
            self.refused = s.refused;
            self.take(&s.config);
        }
        let nav = 196.0;
        ui.fill(
            Area::new(a.x + 8.0, a.y + 8.0, nav - 8.0, a.h - 16.0),
            14.0,
            WHITE.fade(0.035),
        );
        ui.label(
            "Settings",
            Area::new(a.x + 24.0, a.y + 20.0, nav - 32.0, 26.0),
            0.0,
            TITLE,
            TEXT,
        );
        for (n, (page, glyph, name)) in PAGES.iter().enumerate() {
            let r = Area::new(a.x + 16.0, a.y + 60.0 + n as f32 * 38.0, nav - 24.0, 34.0);
            let here = self.page == *page;
            let key = id(("page", n));
            if ui.click(key, r) && !here {
                self.page = *page;
                self.sure = false;
                if *page == Page::Memory {
                    send(Command::ReadMemory);
                }
                ui.k.blur();
            }
            let over = ui.over(r);
            let t = ui.ease(
                key,
                if here {
                    1.0
                } else if over {
                    0.5
                } else {
                    0.0
                },
                0.15,
            );
            ui.fill(r, 9.0, WHITE.fade(0.10 * t));
            let ink = if here { TEXT } else { MUTED };
            ui.icon(
                glyph,
                Area::new(r.x + 8.0, r.y, 22.0, r.h),
                14.0,
                if here { ACCENT } else { MUTED },
            );
            ui.label(
                name,
                Area::new(r.x + 38.0, r.y, r.w - 42.0, r.h),
                0.0,
                BODY.weight(if here { 600 } else { 400 }),
                ink,
            );
        }
        crate::logo::draw(
            ui.c,
            a.x + 24.0,
            a.bottom() - 42.0,
            22.0,
            crate::logo::Heart::default(),
            ui.fade,
        );
        ui.label(
            &format!("Buddy {}", s.version),
            Area::new(a.x + 54.0, a.bottom() - 42.0, nav - 62.0, 22.0),
            0.0,
            SMALL,
            FAINT,
        );

        let x = a.x + nav + 24.0;
        let w = a.w - nav - 24.0 - 28.0;
        let title = PAGES.iter().find(|p| p.0 == self.page).map_or("", |p| p.2);
        ui.label(
            title,
            Area::new(x, a.y + 20.0, w - 40.0, 26.0),
            0.0,
            TITLE,
            TEXT,
        );
        let close = ui.icon_button(
            id("close settings"),
            Area::new(a.right() - 46.0, a.y + 18.0, 30.0, 30.0),
            CLOSE,
            TEXT,
        );

        // What just happened, under the title.
        let mut top = a.y + 58.0;
        if let Some(n) = crate::bar::fresh(s) {
            let c = if n.good { GREEN } else { AMBER };
            top += ui.paragraph(&n.text, x, top, w, SMALL, c) + 8.0;
        }
        let view = Area::new(x - 4.0, top, w + 20.0, a.bottom() - top - 12.0);
        let key = id(("content", self.page));
        let off = ui.scroll(key, view);
        let mut at = At {
            x,
            y: view.y + 2.0 - off,
            w,
        };
        match self.page {
            Page::Keys => self.keys(ui, s, &mut at, send),
            Page::Voice => self.voice(ui, s, &mut at, send),
            Page::Mouse => self.mouse(ui, &mut at, send),
            Page::Memory => self.memory(ui, s, &mut at, send),
            Page::Safety => self.safety(ui, &mut at, send),
            Page::General => self.general(ui, s, &mut at, send),
        }
        ui.scrolled(key, view, at.y + off - view.y + 16.0);
        close
    }

    // ---- pages

    fn keys(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "Kept in Windows' own Credential Manager, never in a file, and sent only to its service.",
        );
        for &(service, name, what, page) in KEYS {
            let stored = s.keys.iter().any(|k| k == service);
            let used = !page.is_empty();
            if !stored && !used {
                continue;
            }
            let open = !stored || self.replacing == Some(service);
            let h = if open { 100.0 } else { 58.0 };
            let c = Area::new(at.x, at.y, at.w, h);
            ui.fill(c, 12.0, WHITE.fade(0.04));
            ui.label(
                name,
                Area::new(c.x + 14.0, c.y + 9.0, 220.0, 20.0),
                0.0,
                HEAD,
                TEXT,
            );
            ui.label(
                what,
                Area::new(c.x + 14.0, c.y + 30.0, 280.0, 18.0),
                0.0,
                SMALL,
                FAINT,
            );
            let mut right = c.right() - 14.0;
            if stored {
                let b = Area::new(right - 76.0, c.y + 14.0, 76.0, 30.0);
                if ui.button(id(("remove", service)), b, "Remove", Kind::Danger) {
                    send(Command::RemoveKey(service.into()));
                }
                let b = Area::new(b.x - 84.0, b.y, 76.0, 30.0);
                let text = if open { "Cancel" } else { "Replace" };
                if used && ui.button(id(("replace", service)), b, text, Kind::Quiet) {
                    self.replacing = if open { None } else { Some(service) };
                    self.texts.remove(service);
                }
                ui.icon(CHECK, Area::new(b.x - 70.0, b.y, 16.0, 30.0), 11.0, GREEN);
                ui.label(
                    "Stored",
                    Area::new(b.x - 52.0, b.y, 46.0, 30.0),
                    0.0,
                    SMALL,
                    GREEN,
                );
            } else {
                let w = ui.c.measure("Get a key", SMALL, 1000.0).0;
                right -= w;
                if ui.link(id(("get", service)), right, c.y + 12.0, "Get a key") {
                    send(Command::Open(Place::Page(page)));
                }
            }
            if open {
                let f = Area::new(c.x + 14.0, c.y + 56.0, c.w - 28.0 - 84.0, 32.0);
                let t = self.texts.entry(service).or_default();
                let e = ui.field(id(("key", service)), f, t, "Paste the key here", true);
                let full = !t.trim().is_empty();
                let save = ui.button(
                    id(("save key", service)),
                    Area::new(f.right() + 8.0, f.y, 76.0, 32.0),
                    "Save",
                    if full { Kind::Main } else { Kind::Quiet },
                );
                if (save || e.entered) && full {
                    let key = std::mem::take(t);
                    send(Command::SetKey(
                        service.into(),
                        Secret::new(key.trim().to_owned()),
                    ));
                    self.replacing = None;
                    self.asked_for = false;
                    ui.k.focus = None;
                }
            }
            at.y += h + 8.0;
        }
    }

    fn voice(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        let (text, c) = match &s.voice {
            Voice::NoKey => ("Needs a free Gemini key (see API key).".to_owned(), AMBER),
            Voice::Failed(why) => (format!("Not running: {why}"), AMBER),
            Voice::Off => ("Off. You can still type to Buddy.".into(), FAINT),
            Voice::Reconnecting => ("Reconnecting to Gemini…".into(), AMBER),
            _ => ("Ready".into(), GREEN),
        };
        if row_switch(ui, at, "Talk with Buddy", "", self.draft.voice.enabled) {
            self.draft.voice.enabled ^= true;
            self.save(send);
        }
        at.y -= 14.0;
        let h = ui.paragraph(&text, at.x, at.y, at.w - 60.0, SMALL, c);
        at.y += h + 14.0;

        let v = &mut self.draft.voice;
        let mut changed = false;
        let a = row(
            ui,
            at,
            "Talk key",
            "Hold it alone and speak; let go to send.",
            220.0,
        );
        let now = usize::from(v.talk_key == TalkKey::RightShift);
        if let Some(i) = ui.choices(id("talk key"), a, &["Right Ctrl", "Right Shift"], now) {
            v.talk_key = [TalkKey::RightCtrl, TalkKey::RightShift][i];
            changed = true;
        }
        changed |= row_slider(
            ui,
            at,
            ("Hold for", "Shorter presses are ordinary shortcuts."),
            &mut v.talk_hold_ms,
            (150, 1000, 50),
            |n| format!("{n} ms"),
        );
        let a = row(
            ui,
            at,
            "Connection",
            "Always open answers a little sooner.",
            220.0,
        );
        let now = usize::from(v.connection == Connection::Always);
        if let Some(i) = ui.choices(id("connection"), a, &["When needed", "Always"], now) {
            v.connection = [Connection::OnDemand, Connection::Always][i];
            changed = true;
        }
        if v.connection == Connection::OnDemand {
            changed |= row_slider(
                ui,
                at,
                ("Stay connected", "After the last thing said."),
                &mut v.keep_open_seconds,
                (10, 600, 10),
                |n| format!("{n} s"),
            );
        }
        let a = row(
            ui,
            at,
            "Microphone",
            "How Windows cleans up the sound.",
            220.0,
        );
        let all = [
            MicProcessing::Default,
            MicProcessing::Communications,
            MicProcessing::Speech,
            MicProcessing::Unprocessed,
        ];
        let names: Vec<String> = ["Windows' own choice", "For calls", "For speech", "Raw"]
            .map(str::to_owned)
            .to_vec();
        let now = all.iter().position(|m| *m == v.mic_processing);
        if let Some(i) = ui.select(id("mic"), a, &names, now, "") {
            v.mic_processing = all[i];
            changed = true;
        }
        if row_switch(
            ui,
            at,
            "Keep transcripts",
            "What you and Buddy said and did, in a file on this PC.",
            self.draft.voice.transcripts,
        ) {
            self.draft.voice.transcripts ^= true;
            changed = true;
        }
        let a = row(ui, at, "Language", "Such as en-US, ur-PK, es-ES.", 220.0);
        let e = ui.field(
            id("language"),
            a,
            self.texts.entry("language").or_default(),
            "en-US",
            false,
        );
        if (e.entered || e.left) && self.texts["language"] != self.draft.voice.language {
            self.draft.voice.language = self.texts["language"].trim().to_owned();
            changed = true;
        }
        let a = row(ui, at, "AI model", "A Gemini Live model.", 220.0);
        if s.keys.iter().any(|k| k == "gemini")
            && s.models.is_empty()
            && !std::mem::replace(&mut self.asked_for, true)
        {
            send(Command::ListModels);
        }
        let e = ui.suggest(
            id("voice model"),
            a,
            self.texts.entry("voice model").or_default(),
            "gemini-4-live",
            &s.models,
        );
        if (e.entered || e.left)
            && !self.texts["voice model"].trim().is_empty()
            && self.texts["voice model"] != self.draft.voice.model
        {
            self.draft.voice.model = self.texts["voice model"].trim().to_owned();
            changed = true;
        }
        if changed {
            self.save(send);
        }
    }

    fn mouse(&mut self, ui: &mut Ui<'_>, at: &mut At, send: Send<'_>) {
        let m = &mut self.draft.mouse;
        let mut changed = false;
        let a = row(ui, at, "How Buddy moves", "", 220.0);
        let now = usize::from(m.motion == Motion::Instant);
        if let Some(i) = ui.choices(id("motion"), a, &["Like a hand", "Instantly"], now) {
            m.motion = [Motion::Natural, Motion::Instant][i];
            changed = true;
        }
        let what = match m.motion {
            Motion::Natural => {
                "The pointer travels to each thing Buddy uses, and stays where it worked. Move \
                 your own mouse and Buddy waits for you."
            }
            Motion::Instant => {
                "The pointer jumps to what Buddy uses, and goes back to where it was."
            }
        };
        note(ui, at, what);
        if m.motion == Motion::Natural {
            changed |= row_slider(ui, at, ("Speed", ""), &mut m.speed, (50, 300, 10), |n| {
                format!("{n} %")
            });
            if ui.button(
                id("try mouse"),
                Area::new(at.x, at.y, 110.0, 32.0),
                "Show me",
                Kind::Quiet,
            ) {
                send(Command::TryMouse);
            }
            at.y += 46.0;
        }
        if changed {
            self.save(send);
        }
    }

    fn memory(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "What Buddy knows and learned, in plain text files on this PC. The notes that fit go \
             along when you ask for something.",
        );
        let m = &mut self.draft.memory;
        let mut changed = false;
        if row_switch(
            ui,
            at,
            "Remember",
            "What you tell it, and what it did for you.",
            m.remember,
        ) {
            m.remember ^= true;
            changed = true;
        }
        if m.remember
            && row_switch(
                ui,
                at,
                "Learn from your corrections",
                "It looks back afterwards and notes what you corrected or how you like things.",
                m.learn,
            )
        {
            m.learn ^= true;
            changed = true;
        }
        if changed {
            self.save(send);
        }

        head(ui, at, "Tell Buddy something about you");
        let f = Area::new(at.x, at.y, at.w - 84.0, 34.0);
        let t = self.texts.entry("remember").or_default();
        let e = ui.field(
            id("remember"),
            f,
            t,
            "My reports are in Documents, one folder a month",
            false,
        );
        let add = ui.button(
            id("add memo"),
            Area::new(f.right() + 8.0, f.y, 76.0, 34.0),
            "Add",
            Kind::Quiet,
        );
        if (add || e.entered) && !t.trim().is_empty() {
            send(Command::Remember(std::mem::take(t).trim().to_owned()));
        }
        at.y += 48.0;

        for (kind, name, none) in [
            (MemoKind::You, "What it knows about you", "Nothing yet."),
            (MemoKind::Learned, "What it learned", "Nothing yet."),
            (MemoKind::Done, "What it did", "Nothing yet."),
        ] {
            head(ui, at, name);
            let mut all: Vec<_> = s.memos.iter().filter(|m| m.kind == kind).collect();
            if kind == MemoKind::Done {
                all.reverse();
                all.truncate(20);
            }
            if all.is_empty() {
                note(ui, at, none);
            }
            for m in all {
                let about = if kind == MemoKind::Learned {
                    m.about.as_str()
                } else {
                    ""
                };
                let key = id(("memo", &m.about, &m.text));
                if text_row(ui, at, key, &m.text, about) {
                    send(Command::Forget(m.clone()));
                }
            }
        }
        at.y += 8.0;
        let text = if self.sure {
            "Yes, erase all of it for good"
        } else {
            "Forget everything"
        };
        let b = Area::new(at.x, at.y, 230.0, 32.0);
        if ui.button(id("forget all"), b, text, Kind::Danger) {
            if self.sure {
                send(Command::ForgetEverything);
            }
            self.sure ^= true;
        }
        at.y += 44.0;
    }

    fn safety(&mut self, ui: &mut Ui<'_>, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "Buddy asks for your yes before it deletes, sends, pays, installs or changes an \
             account, and waits while you use the mouse or keyboard. It can be wrong: watch it \
             where it matters. When you ask for something, and after each thing it does, a \
             picture of your screen goes to Google.",
        );
        let a = row(
            ui,
            at,
            "Stop key",
            "Stops everything Buddy is doing, anywhere.",
            220.0,
        );
        let t = self.texts.entry("stop key").or_default();
        let e = ui.field(id("stop key"), a, t, "Ctrl+Alt+Space", false);
        if e.entered || e.left {
            match t.trim().parse() {
                Ok(c) if c != self.draft.hotkeys.stop => {
                    self.draft.hotkeys.stop = c;
                    self.save(send);
                }
                Ok(_) => {}
                Err(_) => *t = self.draft.hotkeys.stop.to_string(),
            }
        }

        head(ui, at, "Never look into these");
        note(
            ui,
            at,
            "Programs or window titles, beside the password managers Buddy already knows.",
        );
        let mut gone = None;
        for (i, p) in self.draft.privacy.private.iter().enumerate() {
            if memo_row(ui, at, id(("private", i)), p, "") {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            self.draft.privacy.private.remove(i);
            self.save(send);
        }
        let f = Area::new(at.x, at.y, at.w - 84.0, 34.0);
        let t = self.texts.entry("private").or_default();
        let e = ui.field(id("private"), f, t, "MyBank.exe, or part of a title", false);
        let add = ui.button(
            id("add private"),
            Area::new(f.right() + 8.0, f.y, 76.0, 34.0),
            "Add",
            Kind::Quiet,
        );
        if (add || e.entered) && !t.trim().is_empty() {
            let p = std::mem::take(t).trim().to_owned();
            if !self.draft.privacy.private.contains(&p) {
                self.draft.privacy.private.push(p);
                self.save(send);
            }
        }
        at.y += 48.0;
    }

    fn general(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        let mut changed = false;
        let b = &mut self.draft.bar;
        if row_switch(
            ui,
            at,
            "Show the bar",
            "The icon beside the clock opens Buddy when it is hidden.",
            b.show,
        ) {
            b.show ^= true;
            changed = true;
        }
        changed |= row_slider(
            ui,
            at,
            ("Place along the top", "Or drag the bar there."),
            &mut b.position,
            (8, 92, 1),
            |n| format!("{n} %"),
        );
        if row_switch(
            ui,
            at,
            "Show it in screenshots and recordings",
            "Buddy's own eyes then see a black spot where it is.",
            b.in_recordings,
        ) {
            b.in_recordings ^= true;
            changed = true;
        }
        if row_switch(ui, at, "Start with Windows", "", s.starts_with_windows) {
            send(Command::StartWithWindows(!s.starts_with_windows));
        }
        let a = row(ui, at, "Log detail", "", 220.0);
        let all = [
            LogLevel::Error,
            LogLevel::Warn,
            LogLevel::Info,
            LogLevel::Debug,
            LogLevel::Trace,
        ];
        let names: Vec<String> = all.iter().map(|l| l.as_str().to_owned()).collect();
        let now = all.iter().position(|l| *l == self.draft.log.level);
        if let Some(i) = ui.select(id("log"), a, &names, now, "") {
            self.draft.log.level = all[i];
            changed = true;
        }
        if changed {
            self.save(send);
        }
        at.y += 4.0;
        let mut x = at.x;
        for (n, (text, place)) in [
            ("Open the settings file", Place::SettingsFile),
            ("Open Buddy's folder", Place::DataFolder),
        ]
        .into_iter()
        .enumerate()
        {
            let w = ui.button_width(text);
            if ui.button(
                id(("open", n)),
                Area::new(x, at.y, w, 32.0),
                text,
                Kind::Quiet,
            ) {
                send(Command::Open(place));
            }
            x += w + 8.0;
        }
        at.y += 46.0;
        if ui.button(
            id("quit"),
            Area::new(at.x, at.y, 110.0, 32.0),
            "Quit Buddy",
            Kind::Danger,
        ) {
            send(Command::Quit);
        }
        at.y += 40.0;
    }
}

fn note(ui: &mut Ui<'_>, at: &mut At, text: &str) {
    at.y += ui.paragraph(text, at.x, at.y, at.w, SMALL, MUTED) + 12.0;
}

fn head(ui: &mut Ui<'_>, at: &mut At, text: &str) {
    at.y += 6.0;
    ui.label(
        text,
        Area::new(at.x, at.y, at.w, 20.0),
        0.0,
        BODY.weight(600),
        TEXT,
    );
    at.y += 28.0;
}

/// A named setting with room for its control (`w` wide) on the right.
fn row(ui: &mut Ui<'_>, at: &mut At, name: &str, help: &str, w: f32) -> Area {
    let tw = at.w - w - 20.0;
    let a = Area::new(at.right() - w, at.y, w, 34.0);
    let mut h = 34.0;
    if help.is_empty() {
        ui.label(name, Area::new(at.x, at.y, tw, 34.0), 0.0, BODY, TEXT);
    } else {
        ui.label(name, Area::new(at.x, at.y, tw, 20.0), 0.0, BODY, TEXT);
        h = 20.0 + ui.paragraph(help, at.x, at.y + 20.0, tw, SMALL, FAINT);
    }
    at.y += h.max(34.0) + 16.0;
    a
}

fn row_switch(ui: &mut Ui<'_>, at: &mut At, name: &str, help: &str, on: bool) -> bool {
    let a = row(ui, at, name, help, 48.0);
    ui.switch(id(("switch", name)), a.right(), a.y + 6.0, on)
}

fn row_slider(
    ui: &mut Ui<'_>,
    at: &mut At,
    (name, help): (&str, &str),
    v: &mut u32,
    (from, to, step): (u32, u32, u32),
    say: impl Fn(u32) -> String,
) -> bool {
    let a = row(ui, at, name, help, 220.0);
    let done = ui.slider(
        id(("slider", name)),
        Area::new(a.x + 7.0, a.y + 7.0, a.w - 78.0, 20.0),
        v,
        from,
        to,
        step,
    );
    ui.label(&say(*v), a, 1.0, SMALL, MUTED);
    done
}

/// One remembered thing in full, over as many lines as it needs; true when
/// the person forgets it.
fn text_row(ui: &mut Ui<'_>, at: &mut At, key: u64, text: &str, about: &str) -> bool {
    let w = at.w - 60.0;
    let head = if about.is_empty() { 0.0 } else { 18.0 };
    let h = head + ui.c.measure(text, BODY.wrapped(), w).1 + 16.0;
    let r = Area::new(at.x, at.y, at.w, h);
    ui.fill(r, 9.0, WHITE.fade(0.04));
    if !about.is_empty() {
        let a = Area::new(r.x + 12.0, r.y + 7.0, w, 18.0);
        ui.label(about, a, 0.0, SMALL, FAINT);
    }
    ui.paragraph(text, r.x + 12.0, r.y + 8.0 + head, w, BODY, TEXT);
    at.y += h + 6.0;
    ui.icon_button(
        key,
        Area::new(r.right() - 36.0, r.y + (h - 28.0) / 2.0, 28.0, 28.0),
        TRASH,
        RED,
    )
}

/// One listed name; true when the person forgets it.
fn memo_row(ui: &mut Ui<'_>, at: &mut At, key: u64, title: &str, detail: &str) -> bool {
    let h = if detail.is_empty() { 34.0 } else { 48.0 };
    let r = Area::new(at.x, at.y, at.w, h);
    ui.fill(r, 9.0, WHITE.fade(0.04));
    let w = r.w - 56.0;
    if detail.is_empty() {
        ui.label(title, Area::new(r.x + 12.0, r.y, w, h), 0.0, BODY, TEXT);
    } else {
        ui.label(
            title,
            Area::new(r.x + 12.0, r.y + 5.0, w, 20.0),
            0.0,
            BODY,
            TEXT,
        );
        ui.label(
            detail,
            Area::new(r.x + 12.0, r.y + 25.0, w, 18.0),
            0.0,
            SMALL,
            FAINT,
        );
    }
    at.y += h + 6.0;
    ui.icon_button(
        key,
        Area::new(r.right() - 36.0, r.y + (h - 28.0) / 2.0, 28.0, 28.0),
        TRASH,
        RED,
    )
}
