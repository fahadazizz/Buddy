//! The settings behind the gear. Every change is saved at once; text once
//! the person is done with it.

use std::collections::{HashMap, HashSet};

use buddy_core::Config;
use buddy_core::config::{Connection, LogLevel, MicProcessing, Motion, TalkKey};
use buddy_win::canvas::Area;
use buddy_win::secret::Secret;

use crate::theme::*;
use crate::ui::{Kind, Ui, id};
use crate::{Command, Memo, Place, State, Trial, Voice};

/// An AI service the brain can use.
struct Service {
    /// What its models are listed under.
    list: &'static str,
    /// Whose key it uses.
    key: &'static str,
    name: &'static str,
    /// What comes before the model in the settings file.
    prefix: &'static str,
}

const SERVICES: &[Service] = &[
    Service {
        list: "live",
        key: "gemini",
        name: "Gemini Live (free)",
        prefix: "live:",
    },
    Service {
        list: "gemini",
        key: "gemini",
        name: "Gemini",
        prefix: "",
    },
    Service {
        list: "openrouter",
        key: "openrouter",
        name: "OpenRouter",
        prefix: "openrouter:",
    },
    Service {
        list: "openai",
        key: "openai",
        name: "OpenAI",
        prefix: "openai:",
    },
    Service {
        list: "groq",
        key: "groq",
        name: "Groq",
        prefix: "groq:",
    },
    Service {
        list: "nvidia",
        key: "nvidia",
        name: "NVIDIA",
        prefix: "nvidia:",
    },
    Service {
        list: "custom",
        key: "custom",
        name: "Your own address",
        prefix: "custom:",
    },
];
const CUSTOM: usize = 6;

/// (service, name, what it is for, where to get a key)
const KEYS: &[(&str, &str, &str, &str)] = &[
    (
        "gemini",
        "Gemini",
        "The voice, and Buddy's free AI",
        "https://aistudio.google.com/apikey",
    ),
    (
        "openrouter",
        "OpenRouter",
        "Many models, some free",
        "https://openrouter.ai/keys",
    ),
    (
        "openai",
        "OpenAI",
        "GPT models",
        "https://platform.openai.com/api-keys",
    ),
    (
        "groq",
        "Groq",
        "Fast open models",
        "https://console.groq.com/keys",
    ),
    (
        "nvidia",
        "NVIDIA",
        "Open models",
        "https://build.nvidia.com",
    ),
    (
        "custom",
        "Your own address",
        "Only if your service asks for one",
        "",
    ),
];

/// The service and the model a brain's name stands for.
fn split(spec: &str) -> (usize, &str) {
    SERVICES
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.prefix.is_empty())
        .find_map(|(i, s)| Some((i, spec.strip_prefix(s.prefix)?)))
        .unwrap_or((1, spec))
}

fn join(service: usize, model: &str) -> String {
    format!("{}{}", SERVICES[service].prefix, model.trim())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Page {
    Brain,
    Keys,
    Voice,
    Mouse,
    Memory,
    Safety,
    General,
}

const PAGES: &[(Page, &str, &str)] = &[
    (Page::Brain, BULB, "AI"),
    (Page::Keys, KEY, "API keys"),
    (Page::Voice, MIC, "Voice"),
    (Page::Mouse, MOUSE, "Mouse"),
    (Page::Memory, HISTORY, "Memory"),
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
    /// The service picked for deciding and for checking, before a model is.
    picked: [Option<usize>; 2],
    asked_for: HashSet<&'static str>,
    replacing: Option<&'static str>,
    /// "Forget everything" was clicked once.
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
            page: Page::Brain,
            seen: c.clone(),
            refused: 0,
            draft: c.clone(),
            texts: HashMap::new(),
            picked: [None; 2],
            asked_for: HashSet::new(),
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
        self.picked = [None; 2];
        for (k, v) in [
            ("decides", split(&c.brain.decides).1.to_owned()),
            ("checks", split(&c.brain.checks).1.to_owned()),
            ("url", c.brain.custom_url.clone()),
            ("voice model", c.voice.model.clone()),
            ("language", c.voice.language.clone()),
            ("phrases", c.voice.stop_phrases.join(", ")),
            ("stop key", c.hotkeys.stop.to_string()),
        ] {
            self.texts.insert(k, v);
        }
    }

    pub fn open(&mut self, c: &Config) {
        self.take(c);
        self.asked_for.clear();
        self.sure = false;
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
                ui.k.blur();
                if *page == Page::Memory || *page == Page::Safety {
                    send(Command::LoadMemories);
                }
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
            Page::Brain => self.brain(ui, s, &mut at, send),
            Page::Keys => self.keys(ui, s, &mut at, send),
            Page::Voice => self.voice(ui, s, &mut at, send),
            Page::Mouse => self.mouse(ui, &mut at, send),
            Page::Memory => self.memory(ui, s, &mut at, send),
            Page::Safety => self.safety(ui, s, &mut at, send),
            Page::General => self.general(ui, s, &mut at, send),
        }
        ui.scrolled(key, view, at.y + off - view.y + 16.0);
        close
    }

    // ---- pages

    fn brain(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "The AI that looks at the screen and decides each step. The voice always uses Gemini Live.",
        );
        self.ai(ui, s, at, 0, send);

        let two = !self.draft.brain.checks.is_empty() || self.picked[1].is_some();
        if row_switch(
            ui,
            at,
            "Check with a second AI",
            "Another model judges the results and weighs what could go wrong.",
            two,
        ) {
            if two {
                self.picked[1] = None;
                self.texts.insert("checks", String::new());
                if !self.draft.brain.checks.is_empty() {
                    self.draft.brain.checks.clear();
                    self.save(send);
                }
            } else {
                self.picked[1] = Some(2);
            }
        }
        if two {
            self.ai(ui, s, at, 1, send);
        }

        let custom = [0, 1].iter().any(|&n| self.service(n) == Some(CUSTOM));
        if custom {
            head(ui, at, "Address");
            let t = self.texts.entry("url").or_default();
            let e = ui.field(
                id("url"),
                Area::new(at.x, at.y, at.w, 34.0),
                t,
                "http://localhost:11434/v1",
                false,
            );
            at.y += 40.0;
            note(
                ui,
                at,
                "Any service with an OpenAI-style API: Ollama or LM Studio on this PC, or one of your own.",
            );
            if e.entered || e.left {
                let t = self.texts["url"].trim().to_owned();
                if t != self.draft.brain.custom_url {
                    self.draft.brain.custom_url = t;
                    self.asked_for.remove("custom");
                    self.save(send);
                }
            }
        }

        at.y += 6.0;
        let b = Area::new(at.x, at.y, 96.0, 32.0);
        let trying = s.trial == Some(Trial::Running);
        if ui.button(id("try"), b, "Try it", Kind::Main) && !trying {
            send(Command::TryBrain);
        }
        let (text, c) = match &s.trial {
            None => ("Sends one short question.", FAINT),
            Some(Trial::Running) => ("Asking…", MUTED),
            Some(Trial::Works(t)) => (t.as_str(), GREEN),
            Some(Trial::Fails(t)) => (t.as_str(), AMBER),
        };
        let h = ui.paragraph(text, b.right() + 14.0, at.y + 7.0, at.w - 116.0, SMALL, c);
        at.y += h.max(32.0) + 14.0;
    }

    /// The service chosen for deciding (0) or checking (1).
    fn service(&self, n: usize) -> Option<usize> {
        let spec = [&self.draft.brain.decides, &self.draft.brain.checks][n];
        self.picked[n].or((!spec.is_empty()).then(|| split(spec).0))
    }

    /// Choosing a service and its model.
    fn ai(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, n: usize, send: Send<'_>) {
        let names: Vec<String> = SERVICES.iter().map(|s| s.name.to_owned()).collect();
        let field = ["decides", "checks"][n];
        let service = self.service(n);
        let half = 190.0;
        if let Some(i) = ui.select(
            id(("service", n)),
            Area::new(at.x, at.y, half, 34.0),
            &names,
            service,
            "Service",
        ) && Some(i) != service
        {
            self.picked[n] = Some(i);
            // Its models have other names.
            self.texts.insert(
                field,
                if i == 0 {
                    "gemini-4-live".into()
                } else {
                    String::new()
                },
            );
            if i == 0 {
                self.set_ai(n, 0, send);
            }
        }
        let Some(service) = self.service(n) else {
            at.y += 46.0;
            return;
        };
        let sv = &SERVICES[service];
        let has_key = s.keys.iter().any(|k| k == sv.key);
        let reachable = has_key || (service == CUSTOM && !self.draft.brain.custom_url.is_empty());
        if reachable && !s.models.contains_key(sv.list) && self.asked_for.insert(sv.list) {
            send(Command::ListModels(sv.list.to_owned()));
        }
        let models = s.models.get(sv.list).map_or(&[][..], Vec::as_slice);
        let hint = if models.is_empty() {
            "Model name"
        } else {
            "Type to search its models"
        };
        let e = ui.suggest(
            id(("model", n, service)),
            Area::new(at.x + half + 10.0, at.y, at.w - half - 10.0, 34.0),
            self.texts.entry(field).or_default(),
            hint,
            models,
        );
        if e.entered || e.left {
            self.set_ai(n, service, send);
        }
        at.y += 40.0;
        if !has_key && service != CUSTOM {
            ui.label(
                &format!("No {} key yet.", key_name(sv.key)),
                Area::new(at.x, at.y, at.w, 18.0),
                0.0,
                SMALL,
                AMBER,
            );
            let w =
                ui.c.measure(&format!("No {} key yet.", key_name(sv.key)), SMALL, 1000.0)
                    .0;
            if ui.link(id(("add key", n)), at.x + w + 8.0, at.y, "Add it") {
                self.page = Page::Keys;
            }
            at.y += 24.0;
        }
        at.y += 10.0;
    }

    fn set_ai(&mut self, n: usize, service: usize, send: Send<'_>) {
        let field = ["decides", "checks"][n];
        let model = self.texts.get(field).cloned().unwrap_or_default();
        if model.trim().is_empty() {
            return;
        }
        let spec = join(service, &model);
        let to = if n == 0 {
            &mut self.draft.brain.decides
        } else {
            &mut self.draft.brain.checks
        };
        if *to != spec {
            *to = spec;
            self.save(send);
        }
    }

    fn keys(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "Keys are kept in Windows' own Credential Manager, never in a file, and go only to their service.",
        );
        for &(service, name, what, page) in KEYS {
            let stored = s.keys.iter().any(|k| k == service);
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
                if ui.button(id(("replace", service)), b, text, Kind::Quiet) {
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
            } else if !page.is_empty() {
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
                    self.asked_for.clear();
                    ui.k.focus = None;
                }
            }
            at.y += h + 8.0;
        }
    }

    fn voice(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        let (text, c) = match &s.voice {
            Voice::NoKey => ("Needs a free Gemini key (see API keys).".to_owned(), AMBER),
            Voice::Failed(why) => (format!("Not running: {why}"), AMBER),
            Voice::Off => ("Off".into(), FAINT),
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
            "Spoken stop",
            "Stops at once when you say one of the words below, heard on this PC.",
            v.stop_word,
        ) {
            v.stop_word ^= true;
            changed = true;
        }
        if v.stop_word {
            let e = self.line(ui, at, "phrases", "stop, buddy stop");
            if e {
                self.draft.voice.stop_phrases = list(&self.texts["phrases"]);
                changed = true;
            }
        }
        if row_switch(
            ui,
            at,
            "Keep transcripts",
            "What you and Buddy said, in a file on this PC.",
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
        let a = row(ui, at, "Voice model", "A Gemini Live model.", 220.0);
        if s.keys.iter().any(|k| k == "gemini")
            && !s.models.contains_key("live")
            && self.asked_for.insert("live")
        {
            send(Command::ListModels("live".into()));
        }
        let e = ui.suggest(
            id("voice model"),
            a,
            self.texts.entry("voice model").or_default(),
            "gemini-4-live",
            s.models.get("live").map_or(&[][..], Vec::as_slice),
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
                "Buddy presses most things without the pointer, and puts it back when it needs it."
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
        let m = &mut self.draft.memory;
        let mut changed = false;
        if row_switch(
            ui,
            at,
            "Remember tasks",
            "Buddy keeps what it did, uses it next time and can undo it. All on this PC.",
            m.remember,
        ) {
            m.remember ^= true;
            changed = true;
        }
        if m.remember {
            if row_switch(
                ui,
                at,
                "Learn from them",
                "What worked becomes a skill Buddy follows in later tasks.",
                m.learn,
            ) {
                m.learn ^= true;
                changed = true;
            }
            changed |= row_slider(
                ui,
                at,
                ("Keep finished tasks", "What they taught is kept."),
                &mut m.keep_days,
                (1, 365, 1),
                |n| format!("{n} days"),
            );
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
            "My report is the budget file in Documents",
            false,
        );
        let add = ui.button(
            id("add fact"),
            Area::new(f.right() + 8.0, f.y, 76.0, 34.0),
            "Add",
            Kind::Quiet,
        );
        if (add || e.entered) && !t.trim().is_empty() {
            send(Command::Remember(std::mem::take(t).trim().to_owned()));
        }
        at.y += 48.0;

        let Some(all) = &s.memories else {
            note(ui, at, "Reading Buddy's memory…");
            return;
        };
        if let Some(t) = &all.trouble {
            note(ui, at, t);
            return;
        }
        if all.to_learn > 0 {
            let b = Area::new(at.right() - 100.0, at.y, 100.0, 30.0);
            ui.label(
                &format!("{} finished tasks still to learn from.", all.to_learn),
                Area::new(at.x, at.y, at.w - 110.0, 30.0),
                0.0,
                BODY,
                MUTED,
            );
            let text = if s.learning {
                "Learning…"
            } else {
                "Learn now"
            };
            if ui.button(id("learn"), b, text, Kind::Quiet) && !s.learning {
                send(Command::Learn);
            }
            at.y += 44.0;
        }
        memos(ui, at, "What Buddy knows", &all.facts, "Nothing yet.", send);
        memos(
            ui,
            at,
            "Skills it learned",
            &all.skills,
            "None yet: they come from tasks that worked.",
            send,
        );
        memos(ui, at, "Recent tasks", &all.tasks, "None.", send);

        let b = Area::new(at.x, at.y, 230.0, 32.0);
        let text = if self.sure {
            "Yes, erase all of it for good"
        } else {
            "Forget everything"
        };
        if ui.button(id("forget all"), b, text, Kind::Danger) {
            if self.sure {
                send(Command::ForgetEverything);
            }
            self.sure ^= true;
        }
        at.y += 44.0;
    }

    fn safety(&mut self, ui: &mut Ui<'_>, s: &State, at: &mut At, send: Send<'_>) {
        note(
            ui,
            at,
            "Buddy asks for your yes before it deletes, sends, pays or changes the system, and \
             waits while you use the mouse or keyboard.",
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

        if let Some(all) = &s.memories {
            memos(
                ui,
                at,
                "What Buddy may do without asking",
                &all.permissions,
                "Nothing: it asks each time. It offers \"don't ask again\" when it does.",
                send,
            );
        }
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

    /// A full-width text box; true once its text is to be taken.
    fn line(&mut self, ui: &mut Ui<'_>, at: &mut At, key: &'static str, hint: &str) -> bool {
        let e = ui.field(
            id(key),
            Area::new(at.x, at.y, at.w, 34.0),
            self.texts.entry(key).or_default(),
            hint,
            false,
        );
        at.y += 48.0;
        e.entered || e.left
    }
}

fn key_name(key: &str) -> &'static str {
    KEYS.iter().find(|k| k.0 == key).map_or("", |k| k.1)
}

/// "a, b" as a list.
fn list(t: &str) -> Vec<String> {
    t.split(',')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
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

/// One remembered thing; true when the person forgets it.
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

fn memos(ui: &mut Ui<'_>, at: &mut At, name: &str, all: &[Memo], none: &str, send: Send<'_>) {
    head(ui, at, name);
    if all.is_empty() {
        note(ui, at, none);
        return;
    }
    for m in all {
        if memo_row(ui, at, id(("memo", &m.id)), &m.title, &m.detail) {
            send(Command::Forget(m.id.clone()));
        }
    }
    at.y += 10.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brains_name_is_a_service_and_a_model() {
        assert_eq!(split("live:gemini-4-live"), (0, "gemini-4-live"));
        assert_eq!(split("gemini-3.8-flash"), (1, "gemini-3.8-flash"));
        assert_eq!(split("openrouter:a/b:free"), (2, "a/b:free"));
        for spec in ["live:x", "y", "openrouter:a/b:free", "custom:llama:8b"] {
            let (s, m) = split(spec);
            assert_eq!(join(s, m), spec);
        }
        assert_eq!(SERVICES[CUSTOM].list, "custom");
    }
}
