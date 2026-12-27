//! `buddy.toml`: every user setting. Unknown keys and invalid values are errors,
//! so a typo can never silently fall back to a default.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::hotkey::Chord;

/// The file `buddy init-config` writes. A test keeps it equal to `Config::default()`.
pub const DEFAULT_TOML: &str = r#"# Buddy settings. Changes apply while Buddy runs; an invalid edit is rejected
# and the previous settings stay in force (see the log).

[hotkeys]
# Stops whatever Buddy is doing, immediately. Needs Ctrl, Alt or Win unless it
# is Pause or F13-F24.
stop = "Ctrl+Alt+Backspace"

[log]
# error, warn, info, debug or trace. The BUDDY_LOG environment variable overrides it.
level = "info"

[privacy]
# Windows Buddy never looks at or acts in, on top of the password managers it
# knows: a program's file name ("MyBank.exe") or words in a window's title
# ("Online Banking"). They are blacked out in every picture Buddy takes.
private = []

[voice]
# Talk to Buddy. Off: `buddy run` works without voice (the stop key still
# works). Voice also needs a Gemini key: `buddy key set gemini`.
enabled = true
# The Gemini Live model. gemini-4-live has no daily request limit on the free
# tier; gemini-live-1 allows 20 connections a day there. `buddy voice probe`
# checks that the model answers.
model = "gemini-4-live"
# The language Buddy speaks and hears, as a locale such as "en-US", "en-GB"
# or "ur-PK". Pinned for every session: without it a fresh session picked
# its own (measured: one answered in Hindi script after Google dropped the
# session it had been using).
language = "en-US"
# "on_demand": connect when you start talking, close after `keep_open_seconds`
# of quiet; the next connection resumes the conversation. "always": stay
# connected (faster first answer; uses the connection while idle).
connection = "on_demand"
keep_open_seconds = 90
# Hold this key alone to talk; release to send. "right_ctrl" or "right_shift".
# Any other key or mouse button while it is held means a shortcut: Buddy
# does nothing. Listening starts after `talk_hold_ms` (150 to 1000); what
# you said from the moment you pressed still counts.
talk_key = "right_ctrl"
talk_hold_ms = 300
# What Windows does to the microphone's sound: "speech" (processing made for
# speech recognition), "unprocessed" (the device's raw signal, where it
# supports that), "default" (the device's own effects) or "communications"
# (voice-call processing: echo cancellation where offered, noise
# suppression). Measured on a Conexant headset mic: "default" and
# "communications" gated quiet sound and cut the start of words (9-13% of
# speech lost, "Rust" heard as "Russia"); "speech" and "unprocessed" lost
# nothing. `buddy voice mic-compare --gemini` measures them on your mic.
mic_processing = "speech"
# Say a stop phrase alone to stop Buddy (its voice and anything it is doing),
# heard offline by Windows' own speech engine: for when your hands are away
# from the keyboard and mouse (with them on it, any key or mouse movement
# already stops Buddy's hands at once, and the talk key silences its voice).
# Ignored while you hold the talk key, and when it is only Buddy's own voice
# coming back from the speakers. Measured: a stop lands about 0.6 s after
# you finish the word; on, Buddy uses about 100 MB instead of about 20 MB.
stop_word = false
stop_phrases = ["stop", "buddy stop", "cancel"]
# Keep a transcript: what you and Buddy said in every turn, the tools Buddy
# used and every stop, as JSON lines, one file a day, in
# %LOCALAPPDATA%\Buddy\transcripts. It stays on this PC.
transcripts = true

[brain]
# Which AI decides what to do in a task. "live:gemini-4-live" uses the same
# free Gemini Live as the voice. Others: a Gemini model ID, or
# "openrouter:<model>", "openai:<model>", "groq:<model>", "nvidia:<model>" or
# "custom:<model>" (needs `custom_url`). Each uses its own stored key.
decides = "live:gemini-4-live"
# A second AI that judges the results and weighs the risks. Empty: the same.
checks = ""
# Where a "custom" AI answers: any service that speaks the OpenAI chat API,
# such as Ollama on this PC ("http://localhost:11434/v1").
custom_url = ""

[mouse]
# "natural": the pointer travels to where Buddy works, as a hand moves it, and
# stays there. "instant": it is only borrowed for a moment and put back.
motion = "natural"
# How fast it travels, in percent (50 to 300).
speed = 100

[bar]
# Buddy's bar at the top of the screen.
show = true
# Where it is along the top edge, in percent (8 to 92).
position = 50
# Off: screenshots and recordings don't show the bar (and Buddy's own eyes
# see what is under it).
in_recordings = false

[memory]
# Remember tasks, and use what was learned in the next ones. On this PC only.
remember = true
# After a task, turn what worked into skills (one more call to the AI).
learn = true
# How long a finished task's record is kept, in days (1 to 365).
keep_days = 30
"#;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub hotkeys: Hotkeys,
    pub log: Log,
    pub privacy: Privacy,
    pub voice: Voice,
    pub brain: Brain,
    pub mouse: Mouse,
    pub bar: Bar,
    pub memory: Memory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Brain {
    /// Who decides, as "live:<model>", a model ID or "<service>:<model>".
    #[serde(deserialize_with = "brain_spec")]
    pub decides: String,
    /// Who judges results and weighs risks; empty: the same one.
    #[serde(deserialize_with = "brain_spec_or_none")]
    pub checks: String,
    /// The address of a "custom" service; empty: none.
    #[serde(deserialize_with = "custom_url")]
    pub custom_url: String,
}

impl Default for Brain {
    fn default() -> Self {
        Self {
            decides: "live:gemini-4-live".into(),
            checks: String::new(),
            custom_url: String::new(),
        }
    }
}

impl Brain {
    /// The brain as one name: "<decides>+<checks>", or one alone.
    pub fn spec(&self) -> String {
        if self.checks.is_empty() || self.checks == self.decides {
            self.decides.clone()
        } else {
            format!("{}+{}", self.decides, self.checks)
        }
    }
}

fn brain_spec<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    let s = brain_spec_or_none(d)?;
    if s.is_empty() {
        return Err(D::Error::custom("decides is empty: name an AI model"));
    }
    Ok(s)
}

fn brain_spec_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    let s = String::deserialize(d)?.trim().to_owned();
    let ok = s.len() <= 160
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/~@".contains(c));
    if ok {
        Ok(s)
    } else {
        Err(D::Error::custom(format!(
            "{s:?} is not a model name such as \"live:gemini-4-live\" or \"openrouter:<model>\""
        )))
    }
}

/// Whether `url` may be given a key and what is on screen: encrypted, or
/// on this PC or the person's own network.
pub fn safe_address(url: &str) -> bool {
    if let Some(rest) = url.strip_prefix("https://") {
        return !rest.is_empty() && !rest.starts_with('/');
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    if authority.starts_with("[::1]") {
        return true;
    }
    let host = authority.split(':').next().unwrap_or("");
    if host == "localhost" {
        return true;
    }
    host.parse::<std::net::Ipv4Addr>()
        .is_ok_and(|ip| ip.is_loopback() || ip.is_private())
}

fn custom_url<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    let s = String::deserialize(d)?.trim().to_owned();
    if s.is_empty() || (safe_address(&s) && !s.contains(char::is_whitespace)) {
        Ok(s)
    } else {
        Err(D::Error::custom(format!(
            "custom_url = {s:?}: use an https:// address, or http:// for this PC or your own network"
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Mouse {
    pub motion: Motion,
    /// Percent, 50 to 300.
    #[serde(deserialize_with = "mouse_speed")]
    pub speed: u32,
}

impl Default for Mouse {
    fn default() -> Self {
        Self {
            motion: Motion::Natural,
            speed: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    /// Travels to where Buddy works and stays there.
    Natural,
    /// Borrowed for a moment and put back.
    Instant,
}

fn mouse_speed<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    within(d, "speed", 50, 300)
}

fn bar_position<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    within(d, "position", 8, 92)
}

fn keep_days<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    within(d, "keep_days", 1, 365)
}

fn within<'de, D: serde::Deserializer<'de>>(
    d: D,
    name: &str,
    least: u32,
    most: u32,
) -> Result<u32, D::Error> {
    use serde::de::Error;
    let n = u32::deserialize(d)?;
    if (least..=most).contains(&n) {
        Ok(n)
    } else {
        Err(D::Error::custom(format!(
            "{name} = {n}: use {least} to {most}"
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Bar {
    pub show: bool,
    /// Percent of the screen's width, 8 to 92.
    #[serde(deserialize_with = "bar_position")]
    pub position: u32,
    pub in_recordings: bool,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            show: true,
            position: 50,
            in_recordings: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Memory {
    pub remember: bool,
    pub learn: bool,
    #[serde(deserialize_with = "keep_days")]
    pub keep_days: u32,
}

impl Default for Memory {
    fn default() -> Self {
        Self {
            remember: true,
            learn: true,
            keep_days: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Voice {
    /// Off: `buddy run` works without voice.
    pub enabled: bool,
    /// A Gemini Live model ID, without the "models/" prefix.
    #[serde(deserialize_with = "model_id")]
    pub model: String,
    /// The locale Buddy speaks in (BCP-47, e.g. "en-US").
    #[serde(deserialize_with = "locale")]
    pub language: String,
    pub connection: Connection,
    /// `on_demand` only: quiet seconds before closing, 10–600.
    #[serde(deserialize_with = "keep_open")]
    pub keep_open_seconds: u32,
    pub talk_key: TalkKey,
    /// Milliseconds the talk key is held alone before listening starts, 150–1000.
    #[serde(deserialize_with = "talk_hold")]
    pub talk_hold_ms: u32,
    pub mic_processing: MicProcessing,
    /// Listen offline for a spoken stop phrase (Windows' own speech engine).
    pub stop_word: bool,
    /// Write both sides of every turn, tool calls and stops to local JSON
    /// lines.
    pub transcripts: bool,
    /// What counts as stop: 1 to 4 words each.
    #[serde(deserialize_with = "stop_phrases")]
    pub stop_phrases: Vec<String>,
}

fn stop_phrases<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    use serde::de::Error;
    let list = Vec::<String>::deserialize(d)?;
    if list.is_empty() {
        return Err(D::Error::custom(
            "stop_phrases is empty: give at least one, or set stop_word = false",
        ));
    }
    list.into_iter()
        .map(|p| {
            let words: Vec<&str> = p.split_whitespace().collect();
            let plain = words
                .iter()
                .all(|w| w.chars().all(|c| c.is_alphabetic() || c == '\''));
            if (1..=4).contains(&words.len()) && plain {
                Ok(words.join(" ").to_lowercase())
            } else {
                Err(D::Error::custom(format!(
                    "stop phrase {p:?}: use 1 to 4 plain words"
                )))
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicProcessing {
    Default,
    Communications,
    Speech,
    Unprocessed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TalkKey {
    RightCtrl,
    RightShift,
}

fn talk_hold<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    let ms = u32::deserialize(d)?;
    if (150..=1000).contains(&ms) {
        Ok(ms)
    } else {
        Err(D::Error::custom(format!(
            "talk_hold_ms = {ms}: use 150 to 1000"
        )))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    OnDemand,
    Always,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            enabled: true,
            model: "gemini-4-live".into(),
            language: "en-US".into(),
            connection: Connection::OnDemand,
            keep_open_seconds: 90,
            talk_key: TalkKey::RightCtrl,
            talk_hold_ms: 300,
            mic_processing: MicProcessing::Speech,
            stop_word: false,
            transcripts: true,
            stop_phrases: vec!["stop".into(), "buddy stop".into(), "cancel".into()],
        }
    }
}

fn keep_open<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    use serde::de::Error;
    let s = u32::deserialize(d)?;
    if (10..=600).contains(&s) {
        Ok(s)
    } else {
        Err(D::Error::custom(format!(
            "keep_open_seconds = {s}: use 10 to 600"
        )))
    }
}

fn locale<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    let l = String::deserialize(d)?;
    // A language (2-3 letters), then a region (2 letters or 3 digits).
    let mut parts = l.split('-');
    let lang = parts.next().unwrap_or_default();
    let region = parts.next();
    let ok = (2..=3).contains(&lang.len())
        && lang.chars().all(|c| c.is_ascii_lowercase())
        && region.is_some_and(|r| {
            (r.len() == 2 && r.chars().all(|c| c.is_ascii_uppercase()))
                || (r.len() == 3 && r.chars().all(|c| c.is_ascii_digit()))
        })
        && parts.next().is_none();
    if ok {
        Ok(l)
    } else {
        Err(D::Error::custom(format!(
            "language = {l:?}: use a locale such as \"en-US\", \"en-GB\" or \"ur-PK\""
        )))
    }
}

fn model_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    use serde::de::Error;
    let m = String::deserialize(d)?;
    let ok = !m.is_empty()
        && m.len() <= 80
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._".contains(c));
    if ok {
        Ok(m)
    } else {
        Err(D::Error::custom(format!(
            "{m:?} is not a model ID (letters, digits, '-', '.', '_'; e.g. \"gemini-4-live\")"
        )))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Privacy {
    /// Program file names or window-title words; see DEFAULT_TOML.
    pub private: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Hotkeys {
    #[serde(with = "chord_text")]
    pub stop: Chord,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            stop: "Ctrl+Alt+Backspace"
                .parse()
                .expect("default stop chord is valid"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Log {
    pub level: LogLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("no config file at {0}")]
    NotFound(PathBuf),
    #[error("can't read {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("invalid config in {path}: {message}")]
    Invalid { path: PathBuf, message: String },
}

impl Config {
    /// Parses and validates TOML text. `origin` only labels errors.
    pub fn from_toml(text: &str, origin: &Path) -> Result<Self, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError::Invalid {
            path: origin.to_owned(),
            message: e.to_string(),
        })
    }

    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_toml(&text, path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(ConfigError::NotFound(path.to_owned()))
            }
            Err(source) => Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }),
        }
    }
}

mod chord_text {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    use crate::hotkey::Chord;

    pub fn serialize<S: Serializer>(c: &Chord, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(c)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Chord, D::Error> {
        let text = String::deserialize(d)?;
        text.parse()
            .map_err(|e| D::Error::custom(format!("{text:?}: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Config, ConfigError> {
        Config::from_toml(text, Path::new("test.toml"))
    }

    #[test]
    fn default_file_matches_default_config() {
        assert_eq!(parse(DEFAULT_TOML).unwrap(), Config::default());
    }

    #[test]
    fn empty_file_means_defaults() {
        assert_eq!(parse("").unwrap(), Config::default());
    }

    #[test]
    fn reads_values() {
        let c = parse("[hotkeys]\nstop = \"Pause\"\n[log]\nlevel = \"debug\"\n").unwrap();
        assert_eq!(c.hotkeys.stop.to_string(), "Pause");
        assert_eq!(c.log.level, LogLevel::Debug);
        let c = parse("[voice]\nconnection = \"always\"\nkeep_open_seconds = 30\n").unwrap();
        assert_eq!(c.voice.connection, Connection::Always);
        assert_eq!(c.voice.keep_open_seconds, 30);
        let c = parse("[voice]\ntalk_key = \"right_shift\"\ntalk_hold_ms = 500\n").unwrap();
        assert_eq!(
            (c.voice.talk_key, c.voice.talk_hold_ms),
            (TalkKey::RightShift, 500)
        );
        let c = parse("[voice]\nmic_processing = \"unprocessed\"\n").unwrap();
        assert_eq!(c.voice.mic_processing, MicProcessing::Unprocessed);
        assert_eq!(c.voice.model, "gemini-4-live");
        assert!(c.voice.enabled);
        assert!(!parse("[voice]\nenabled = false\n").unwrap().voice.enabled);
        assert!(!c.voice.stop_word, "off unless asked for");
        assert!(c.voice.transcripts);
        assert!(
            !parse("[voice]\ntranscripts = false\n")
                .unwrap()
                .voice
                .transcripts
        );
        assert!(
            parse("[voice]\nstop_word = true\n")
                .unwrap()
                .voice
                .stop_word
        );
        let c = parse("[voice]\nstop_phrases = [\"Hold  On\", \"halt\"]\n").unwrap();
        assert_eq!(c.voice.stop_phrases, ["hold on", "halt"]);
        for bad in [
            "[]",
            "[\"\"]",
            "[\"stop!\"]",
            "[\"one two three four five\"]",
        ] {
            let e = parse(&format!("[voice]\nstop_phrases = {bad}\n")).unwrap_err();
            assert!(e.to_string().contains("stop"), "{bad}: {e}");
        }
    }

    #[test]
    fn a_brain_can_be_one_or_two() {
        let c = parse("[brain]\ndecides = \"openrouter:z-ai/glm-5.3:free\"\n").unwrap();
        assert_eq!(c.brain.spec(), "openrouter:z-ai/glm-5.3:free");
        let c = parse("[brain]\nchecks = \"openai:x\"\n").unwrap();
        assert_eq!(c.brain.spec(), "live:gemini-4-live+openai:x");
        for ok in [
            "https://ai.example.com/v1",
            "http://localhost:11434/v1",
            "http://192.168.1.9:1234/v1",
        ] {
            assert!(safe_address(ok), "{ok}");
        }
        assert!(!safe_address("http://8.8.8.8/v1") && !safe_address("ftp://localhost"));
    }

    #[test]
    fn takes_locales() {
        for (text, want) in [("en-GB", "en-GB"), ("ur-PK", "ur-PK"), ("es-419", "es-419")] {
            let c = parse(&format!("[voice]\nlanguage = \"{text}\"\n")).unwrap();
            assert_eq!(c.voice.language, want);
        }
    }

    #[test]
    fn rejects_typos_and_bad_values() {
        for bad in [
            "[hotkeys]\nstpo = \"Pause\"\n",
            "[hotkey]\nstop = \"Pause\"\n",
            "[hotkeys]\nstop = \"Shift+A\"\n",
            "[hotkeys]\nstop = 5\n",
            "[log]\nlevel = \"loud\"\n",
            "[voice]\nmodel = \"\"\n",
            "[voice]\nmodel = \"models/gemini x\"\n",
            "[voice]\nconnection = \"sometimes\"\n",
            "[voice]\nkeep_open_seconds = 5\n",
            "[voice]\nkeep_open_seconds = 601\n",
            "[voice]\ntalk_key = \"fn\"\n",
            "[voice]\ntalk_hold_ms = 100\n",
            "[voice]\nmic_processing = \"loud\"\n",
            "[voice]\nlanguage = \"english\"\n",
            "[voice]\nlanguage = \"en\"\n",
            "[voice]\nlanguage = \"en-us\"\n",
            "[voice]\nlanguage = \"en-US-x\"\n",
            "[brain]\ndecides = \"\"\n",
            "[brain]\ndecides = \"a model\"\n",
            "[brain]\ncustom_url = \"http://example.com/v1\"\n",
            "[brain]\ncustom_url = \"http://localhost@example.com/v1\"\n",
            "[mouse]\nspeed = 10\n",
            "[mouse]\nmotion = \"slow\"\n",
            "[memory]\nkeep_days = 0\n",
            "not toml at all = = =",
        ] {
            let err = parse(bad).unwrap_err();
            assert!(
                matches!(err, ConfigError::Invalid { .. }),
                "{bad:?} gave {err}"
            );
        }
    }

    #[test]
    fn invalid_chord_error_names_the_problem() {
        let err = parse("[hotkeys]\nstop = \"Shift+A\"\n")
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Shift+A") && err.contains("needs Ctrl"),
            "{err}"
        );
    }

    #[test]
    fn missing_file_is_distinguished() {
        let err = Config::load(Path::new("definitely/not/here/buddy.toml")).unwrap_err();
        assert!(matches!(err, ConfigError::NotFound(_)));
    }
}
