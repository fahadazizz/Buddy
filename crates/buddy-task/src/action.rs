//! The brain's tools: their declarations (one set for every brain) and the
//! parsing of a call into an [`Action`]. A call with only one possible reading
//! is taken as meant ([`as_meant`]); any other that doesn't parse is never
//! guessed at: the brain is told what was wrong and chooses again.

use buddy_core::Modifiers;
use buddy_see::hands::Expect;
use serde_json::{Value, json};

use crate::world::View;

/// What the brain expects an action to change, as it said it. Turned into
/// the hands' [`Expect`] when it makes sense; when it doesn't, the action is
/// judged by what changed and the brain is told its expectation was unclear.
#[derive(Debug, Clone, PartialEq)]
pub struct ExpectSpec {
    pub raw: Value,
    pub expect: Option<Expect>,
}

impl ExpectSpec {
    pub fn parse(v: Option<&Value>) -> Self {
        // The compact form: "appears Saved", "value Total = 15".
        if let Some(t) = v.and_then(Value::as_str) {
            return Self::parse_text(t);
        }
        let raw = v.cloned().unwrap_or(Value::Null);
        let s = |k: &str| {
            raw.get(k)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned)
        };
        let kind = s("kind").unwrap_or_default().to_lowercase();
        let (phrase, of) = (s("phrase"), s("of"));
        let expect = match kind.as_str() {
            "window" => phrase.map(Expect::Window),
            "appears" | "appear" => phrase.map(Expect::Appears),
            "disappears" | "disappear" => phrase.map(Expect::Disappears),
            "value" => match (of, phrase) {
                (Some(of), Some(is)) => Some(Expect::Value { of, is }),
                _ => None,
            },
            "gains" => match (of, phrase) {
                (Some(of), Some(text)) => Some(Expect::Gains { of, text }),
                _ => None,
            },
            "changed" | "changes" => of.or(phrase).map(Expect::Changed),
            "focus" | "focused" => phrase.or(of).map(Expect::Focus),
            _ => None,
        };
        Self { raw, expect }
    }

    /// "kind rest": window / appears / disappears / focus take a phrase;
    /// "value NAME = TEXT", "gains NAME + TEXT", "changed NAME".
    fn parse_text(t: &str) -> Self {
        let t = t.trim();
        let (kind, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
        let kind = kind.trim_end_matches(':').to_lowercase();
        let rest = unrole(rest);
        let rest = rest.as_str();
        let split = |sep: char| {
            rest.split_once(sep)
                .map(|(a, b)| (unrole(a), unrole(b)))
                .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        };
        let mut raw = serde_json::Map::new();
        raw.insert("kind".into(), json!(kind));
        let phrase = (!rest.is_empty()).then(|| rest.to_owned());
        let expect = match kind.as_str() {
            "window" => phrase
                .as_deref()
                .map(|w| {
                    // The outcome lines' own words, copied back.
                    let w = w
                        .strip_prefix("title now")
                        .or_else(|| w.strip_prefix("now in front:"))
                        .unwrap_or(w);
                    unrole(w)
                })
                .filter(|w| !w.is_empty())
                .map(Expect::Window),
            "appears" | "appear" | "shows" => phrase.clone().map(Expect::Appears),
            "disappears" | "disappear" | "gone" => phrase.clone().map(Expect::Disappears),
            "focus" | "focused" => phrase.clone().map(Expect::Focus),
            "changed" | "changes" => phrase.clone().map(Expect::Changed),
            "value" => split('=').map(|(of, is)| {
                raw.insert("of".into(), json!(of));
                raw.insert("phrase".into(), json!(is));
                Expect::Value { of, is }
            }),
            "gains" => split('+').map(|(of, text)| {
                raw.insert("of".into(), json!(of));
                raw.insert("phrase".into(), json!(text));
                Expect::Gains { of, text }
            }),
            _ => None,
        };
        if !raw.contains_key("phrase")
            && let Some(p) = phrase
        {
            raw.insert("phrase".into(), json!(p));
        }
        raw.insert("text".into(), json!(t));
        Self {
            raw: Value::Object(raw),
            expect,
        }
    }

    pub fn none() -> Self {
        Self {
            raw: Value::Null,
            expect: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Press,
    Toggle,
    Select,
    Open,
    Expand,
    Collapse,
    Focus,
    ScrollIntoView,
    SetText,
    /// Selects words inside a text, as dragging over them does.
    SelectText,
}

impl Verb {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "press" | "invoke" | "click" => Self::Press,
            "toggle" | "check" | "uncheck" => Self::Toggle,
            "select" => Self::Select,
            "open" | "double_click" => Self::Open,
            "expand" => Self::Expand,
            "collapse" | "close" => Self::Collapse,
            "focus" => Self::Focus,
            "scroll_into_view" => Self::ScrollIntoView,
            "set_text" => Self::SetText,
            "select_text" | "highlight" => Self::SelectText,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Press => "press",
            Self::Toggle => "toggle",
            Self::Select => "select",
            Self::Open => "open",
            Self::Expand => "expand",
            Self::Collapse => "collapse",
            Self::Focus => "focus",
            Self::ScrollIntoView => "scroll to",
            Self::SetText => "set the text of",
            Self::SelectText => "select text in",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Click,
    DoubleClick,
    RightClick,
    Hover,
    /// Press here, move there, let go.
    Drag(Spot),
}

/// Where a pointer gesture lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Control(u32),
    /// 0-1000 across and down the active window.
    InWindow {
        x: u16,
        y: u16,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Act {
        control: u32,
        verb: Verb,
        text: Option<String>,
        expect: ExpectSpec,
    },
    Type {
        control: u32,
        text: String,
        expect: ExpectSpec,
    },
    Keys {
        keys: String,
        expect: ExpectSpec,
    },
    Point {
        at: Spot,
        gesture: Gesture,
        /// Keys held meanwhile (Ctrl-click, Shift-click, Ctrl-drag).
        held: Modifiers,
        expect: ExpectSpec,
    },
    Scroll {
        control: Option<u32>,
        down: bool,
        until: Option<String>,
    },
    Open {
        what: String,
    },
    /// A PowerShell command, run as the person (PLAN.md §7.2).
    Run {
        command: String,
        expect: ExpectSpec,
    },
    Switch {
        window: String,
    },
    Wait {
        expect: ExpectSpec,
        seconds: u32,
    },
    Ask {
        question: String,
    },
    Done {
        summary: String,
        evidence: String,
    },
    Cannot {
        reason: String,
    },
}

impl Action {
    /// The control the action works on, if any.
    pub fn control(&self) -> Option<u32> {
        match self {
            Self::Act { control, .. } | Self::Type { control, .. } => Some(*control),
            Self::Point {
                at: Spot::Control(c),
                ..
            } => Some(*c),
            Self::Scroll { control, .. } => *control,
            _ => None,
        }
    }

    /// Drops an expectation that can't be checked: a change of a control that
    /// isn't there.
    pub fn drop_empty_expectation(&mut self, view: &View) {
        let (Self::Act { expect, .. }
        | Self::Type { expect, .. }
        | Self::Keys { expect, .. }
        | Self::Point { expect, .. }) = self
        else {
            return;
        };
        if let Some(Expect::Changed(of) | Expect::Gains { of, .. }) = &expect.expect
            && !view
                .controls
                .iter()
                .any(|c| c.name.trim().eq_ignore_ascii_case(of.trim()))
        {
            expect.expect = None;
        }
    }

    /// The control a drag ends on, if it ends on one.
    pub fn drop_control(&self) -> Option<u32> {
        match self {
            Self::Point {
                gesture: Gesture::Drag(Spot::Control(c)),
                ..
            } => Some(*c),
            _ => None,
        }
    }

    /// What the brain expects it to change, if it said.
    pub fn expect(&self) -> Option<&ExpectSpec> {
        match self {
            Self::Act { expect, .. }
            | Self::Type { expect, .. }
            | Self::Keys { expect, .. }
            | Self::Point { expect, .. }
            | Self::Wait { expect, .. }
            | Self::Run { expect, .. } => Some(expect),
            _ => None,
        }
    }

    /// Whether it changes anything on the PC (as opposed to asking,
    /// finishing or waiting).
    pub fn acts(&self) -> bool {
        !matches!(
            self,
            Self::Ask { .. } | Self::Done { .. } | Self::Cannot { .. } | Self::Wait { .. }
        )
    }

    /// The same action on the same target, for spotting repeats.
    pub fn signature(&self) -> String {
        match self {
            Self::Act {
                control,
                verb,
                text,
                ..
            } => format!("act {control} {verb:?} {text:?}"),
            Self::Type { control, text, .. } => format!("type {control} {text:?}"),
            Self::Keys { keys, .. } => format!("keys {}", keys.to_lowercase()),
            Self::Point { at, gesture, .. } => format!("point {at:?} {gesture:?}"),
            Self::Scroll {
                control,
                down,
                until,
            } => format!("scroll {control:?} {down} {until:?}"),
            Self::Open { what } => format!("open {}", what.to_lowercase()),
            Self::Run { command, .. } => format!("run {}", command.trim()),
            Self::Switch { window } => format!("switch {}", window.to_lowercase()),
            Self::Wait { .. } => "wait".into(),
            Self::Ask { question } => format!("ask {question}"),
            Self::Done { .. } => "done".into(),
            Self::Cannot { .. } => "cannot".into(),
        }
    }
}

/// One parsed call: the action and the brain's carried notes.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub action: Action,
    /// The brain's own short plan and progress, given back next step.
    pub note: Option<String>,
    /// The name the brain gave the control it means, checked against the
    /// control's number before anything is done.
    pub named: Option<String>,
}

/// The call as a person would take it, where only one reading is possible:
/// - no control, or number 0 (none has it): the one control with the name
///   given; for typing, the field the cursor is in; for a press at a
///   position, that spot;
/// - a pointer gesture given with a press (a drag, a double-click, or a
///   spot inside a text): that gesture;
/// - a value to set, given only as the value expected: that value.
/// - a verb given as the action ("do": "press"): `act` with that verb.
///
/// Anything else stays as it came, to be refused with what is missing.
pub fn as_meant(item: &Value, view: &View) -> Value {
    let mut m = item.clone();
    let Some(o) = m.as_object_mut() else {
        return m;
    };
    let text = |o: &serde_json::Map<String, Value>, k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    for k in ["control", "to_control"] {
        let none = o.get(k).is_some_and(|v| {
            v.is_null() || v.as_f64() == Some(0.0) || v.as_str().is_some_and(|s| s.trim() == "0")
        });
        if none {
            o.remove(k);
        }
    }
    // What to do to a control, named as the action itself: `act` with it.
    const ACTIONS: [&str; 9] = [
        "act",
        "type_text",
        "keys",
        "point",
        "scroll",
        "open",
        "switch_window",
        "wait",
        "run",
    ];
    if let Some(d) = text(o, "do").map(|d| d.to_lowercase())
        && !ACTIONS.contains(&d.as_str())
        && Verb::parse(&d).is_some()
    {
        o.insert("do".into(), json!("act"));
        o.insert("verb".into(), json!(d));
    }
    let what = text(o, "do").unwrap_or_default();
    let verb = text(o, "verb").unwrap_or_default().to_lowercase();
    if !o.contains_key("control")
        && matches!(what.as_str(), "act" | "type_text" | "point" | "scroll")
        && let Some(n) = text(o, "name")
    {
        let mut same = view
            .controls
            .iter()
            .filter(|c| c.name.trim().eq_ignore_ascii_case(&n));
        if let (Some(c), None) = (same.next(), same.next()) {
            o.insert("control".into(), json!(c.id));
        }
    }
    // Pressing with a key held (Ctrl to add to a selection, Shift to extend
    // it) is a click with that key held.
    if what == "act"
        && matches!(verb.as_str(), "" | "press" | "click" | "select" | "toggle")
        && o.contains_key("control")
        && text(o, "keys").is_some_and(|k| held_keys(&k).is_some())
    {
        o.insert("do".into(), json!("point"));
        o.insert("gesture".into(), json!("click"));
        return m;
    }
    // Pressing with a gesture of the mouse is that gesture. Inside a text,
    // where one presses matters: the cursor goes there.
    if what == "act" && matches!(verb.as_str(), "" | "press" | "click" | "focus" | "open") {
        let gesture = text(o, "gesture").unwrap_or_default().to_lowercase();
        let spot = ["x", "y"]
            .iter()
            .all(|k| o.get(*k).is_some_and(Value::is_number));
        let in_a_text = o
            .get("control")
            .and_then(Value::as_u64)
            .and_then(|id| view.control(u32::try_from(id).ok()?))
            .is_some_and(|c| matches!(c.role.as_str(), "edit" | "document"));
        let as_gesture = match gesture.as_str() {
            "drag" | "double_click" | "right_click" | "hover" => Some(gesture.as_str()),
            "" | "click" if spot && in_a_text && verb != "open" => Some("click"),
            _ => None,
        };
        if let Some(g) = as_gesture {
            let g = g.to_owned();
            o.insert("do".into(), json!("point"));
            o.insert("gesture".into(), json!(g));
            if spot && in_a_text {
                o.remove("control");
            }
            return m;
        }
    }
    if !o.contains_key("control") {
        let at_a_spot =
            o.get("x").is_some_and(Value::is_number) && o.get("y").is_some_and(Value::is_number);
        match (what.as_str(), Verb::parse(&verb)) {
            ("act", Some(v @ (Verb::Press | Verb::Open))) if at_a_spot => {
                let gesture = if v == Verb::Open {
                    "double_click"
                } else {
                    "click"
                };
                o.insert("do".into(), json!("point"));
                o.insert("gesture".into(), json!(gesture));
            }
            ("type_text", _) if !at_a_spot => {
                if let Some(c) = view.focused() {
                    o.insert("control".into(), json!(c.id));
                }
            }
            _ => {}
        }
    }
    if what == "act"
        && Verb::parse(&verb) == Some(Verb::SetText)
        && text(o, "text").is_none()
        && let Some(Expect::Value { of, is }) = ExpectSpec::parse(o.get("expect")).expect
        && o.get("control")
            .and_then(Value::as_u64)
            .and_then(|id| view.control(u32::try_from(id).ok()?))
            .is_some_and(|c| c.name.trim().eq_ignore_ascii_case(&of))
    {
        o.insert("text".into(), json!(is));
    }
    m
}

/// Keys held during a click, as written ("ctrl", "ctrl+shift"); None when
/// anything else is among them.
fn held_keys(keys: &str) -> Option<Modifiers> {
    let mut m = Modifiers::NONE;
    for k in keys.split(['+', ' ']).filter(|k| !k.is_empty()) {
        match k.to_lowercase().as_str() {
            "ctrl" | "control" => m = m | Modifiers::CTRL,
            "shift" => m = m | Modifiers::SHIFT,
            "alt" => m = m | Modifiers::ALT,
            _ => return None,
        }
    }
    (m != Modifiers::NONE).then_some(m)
}

/// Turns a tool call into a [`Call`]; Err says plainly what was wrong.
pub fn parse(name: &str, args: &Value) -> Result<Call, String> {
    let s = |k: &str| {
        args.get(k)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .filter(|t| !t.trim().is_empty())
    };
    let need = |k: &str| s(k).ok_or_else(|| format!("`{name}` needs `{k}`"));
    let num = |k: &str| {
        args.get(k).and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
                .or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
        })
    };
    let control = |k: &str| {
        num(k)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("`{name}` needs `{k}`: a control's number"))
    };
    let expect = || ExpectSpec::parse(args.get("expect"));
    let action = match name {
        "act" => {
            let verb_s = need("verb")?;
            let verb = Verb::parse(&verb_s.to_lowercase())
                .ok_or_else(|| format!("`act` has no verb `{verb_s}`"))?;
            let text = s("text");
            if verb == Verb::SelectText && text.is_none() {
                return Err("select_text needs `text`: the words to select".into());
            }
            if verb == Verb::SetText && text.is_none() {
                return Err(
                    "set_text needs `text`: what to put there (for a slider, the number)".into(),
                );
            }
            Action::Act {
                control: control("control")?,
                verb,
                text,
                expect: expect(),
            }
        }
        "type_text" => Action::Type {
            control: num("control").and_then(|n| u32::try_from(n).ok()).ok_or(
                "`type_text` types where the cursor is, and it is in no field now: press the \
                     field first, or give its number",
            )?,
            text: args
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
                .ok_or("`type_text` needs `text`")?
                .to_owned(),
            expect: expect(),
        },
        "keys" => Action::Keys {
            keys: need("keys")?,
            expect: expect(),
        },
        "point" => {
            let to = match (num("to_control"), num("to_x"), num("to_y")) {
                (Some(c), _, _) => u32::try_from(c).ok().map(Spot::Control),
                (None, Some(x), Some(y)) if x <= 1000 && y <= 1000 => Some(Spot::InWindow {
                    x: x as u16,
                    y: y as u16,
                }),
                _ => None,
            };
            let gesture = match s("gesture").as_deref().map(str::to_lowercase).as_deref() {
                Some("click") | None => Gesture::Click,
                Some("double_click") => Gesture::DoubleClick,
                Some("right_click") => Gesture::RightClick,
                Some("hover") => Gesture::Hover,
                Some("drag") => Gesture::Drag(
                    to.ok_or("a drag needs `to_control`, or `to_x` and `to_y` from 0 to 1000")?,
                ),
                Some(g) => return Err(format!("`point` has no gesture `{g}`")),
            };
            // A control given with a position too (copied from the screen
            // text) is taken by its number: its name is checked against the
            // `name` given, so a number meant for another control is refused.
            let at = match (num("control"), num("x"), num("y")) {
                (Some(c), _, _) => Spot::Control(
                    u32::try_from(c).map_err(|_| "`point`: no such control".to_string())?,
                ),
                (None, Some(x), Some(y)) if x <= 1000 && y <= 1000 => Spot::InWindow {
                    x: x as u16,
                    y: y as u16,
                },
                _ => {
                    return Err(
                        "`point` needs `control`, or `x` and `y` from 0 to 1000".to_string()
                    );
                }
            };
            Action::Point {
                at,
                gesture,
                held: s("keys").map_or(Ok(Modifiers::NONE), |k| {
                    held_keys(&k).ok_or(format!(
                        "`point` holds only ctrl, shift or alt while it clicks, not \"{k}\""
                    ))
                })?,
                expect: expect(),
            }
        }
        "scroll" => Action::Scroll {
            control: num("control").and_then(|n| u32::try_from(n).ok()),
            down: s("direction").is_none_or(|d| !d.eq_ignore_ascii_case("up")),
            until: s("until"),
        },
        "open" => Action::Open {
            what: need("what")?,
        },
        "run" => Action::Run {
            command: need("command")?,
            expect: expect(),
        },
        "switch_window" => Action::Switch {
            window: need("window")?,
        },
        "wait" => Action::Wait {
            expect: expect(),
            seconds: num("seconds").unwrap_or(5).clamp(1, 30) as u32,
        },
        "ask" => Action::Ask {
            question: need("question")?,
        },
        "done" => Action::Done {
            summary: need("summary")?,
            evidence: need("evidence")?,
        },
        "cannot" => Action::Cannot {
            reason: need("reason")?,
        },
        other => return Err(format!("there is no tool `{other}`")),
    };
    Ok(Call {
        action,
        note: s("note"),
        named: s("name"),
    })
}

/// A control as the screen lists it (`edit "Name"`, `list_item "a.txt"`)
/// to the bare name or text the checks compare, and stray quotes off.
fn unrole(s: &str) -> String {
    let s = s.trim();
    if let Some((role, rest)) = s.split_once(char::is_whitespace) {
        let rest = rest.trim();
        if !role.is_empty()
            && role.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && rest.len() >= 2
            && rest.starts_with('"')
            && rest.ends_with('"')
        {
            return rest[1..rest.len() - 1].trim().to_owned();
        }
    }
    s.trim_matches('"').trim().to_owned()
}

/// Tool declarations (JSON-schema style, lower-case types) with upper-case
/// types, as the Live API takes them.
pub fn upper_case_types(mut tools: Vec<Value>) -> Vec<Value> {
    fn up(v: &mut Value) {
        match v {
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    match (k.as_str(), &mut *x) {
                        ("type", Value::String(s)) => *s = s.to_uppercase(),
                        // Property names are data, not schema: only recurse
                        // into their schemas.
                        _ => up(x),
                    }
                }
            }
            Value::Array(a) => a.iter_mut().for_each(up),
            _ => {}
        }
    }
    for t in &mut tools {
        up(&mut t["parameters"]);
    }
    tools
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_held_while_pressing_is_held_during_the_click() {
        let v = View::default();
        let read = |x: Value| {
            let m = as_meant(&x, &v);
            parse(m["do"].as_str().unwrap(), &m)
        };
        for x in [
            json!({"do": "act", "verb": "press", "control": 5, "keys": "ctrl"}),
            json!({"do": "point", "gesture": "click", "control": 5, "keys": "Ctrl"}),
        ] {
            let Action::Point { held, gesture, .. } = read(x).unwrap().action else {
                panic!()
            };
            assert_eq!((held, gesture), (Modifiers::CTRL, Gesture::Click));
        }
        // Not silently dropped when it can't be held.
        assert!(read(json!({"do": "point", "control": 5, "keys": "ctrl+s"})).is_err());
    }

    #[test]
    fn a_verb_given_as_the_action_is_that_act() {
        let v = View::default();
        let did = |x: Value| {
            let m = as_meant(&x, &v);
            (m["do"].clone(), m["verb"].clone())
        };
        for verb in ["press", "select_text", "set_text", "toggle"] {
            let x = json!({"do": verb, "control": 5, "text": "a", "verb": "select"});
            assert_eq!(did(x), (json!("act"), json!(verb)), "{verb}");
        }
        // An action of its own stays one, and nonsense stays refused.
        for other in ["open", "run", "keys", "dance"] {
            let x = json!({"do": other, "control": 5});
            assert_eq!(did(x), (json!(other), Value::Null), "{other}");
        }
    }

    #[test]
    fn parses_an_act_with_its_expectation() {
        let c = parse(
            "act",
            &json!({"control": 30, "verb": "press", "expect": {"kind": "value", "of": "Display", "phrase": "1"}, "note": "start"}),
        )
        .unwrap();
        assert_eq!(c.note.as_deref(), Some("start"));
        let Action::Act {
            control,
            verb,
            expect,
            ..
        } = c.action
        else {
            panic!()
        };
        assert_eq!((control, verb), (30, Verb::Press));
        assert_eq!(
            expect.expect,
            Some(Expect::Value {
                of: "Display".into(),
                is: "1".into()
            })
        );
    }

    #[test]
    fn compact_expectations_are_read() {
        let e = |t: &str| ExpectSpec::parse(Some(&json!(t))).expect;
        assert_eq!(
            e("appears Display is 84"),
            Some(Expect::Appears("Display is 84".into()))
        );
        assert_eq!(
            e("window: Untitled - Notepad"),
            Some(Expect::Window("Untitled - Notepad".into()))
        );
        assert_eq!(
            e("value Name = Grace Hopper"),
            Some(Expect::Value {
                of: "Name".into(),
                is: "Grace Hopper".into()
            })
        );
        assert_eq!(
            e("gains Message + hello"),
            Some(Expect::Gains {
                of: "Message".into(),
                text: "hello".into()
            })
        );
        assert_eq!(e("value Name"), None, "no value given");
        assert_eq!(e("sparkles x"), None);
        // A control written as the screen lists it.
        assert_eq!(
            e("value edit \"beta\" = beta-final"),
            Some(Expect::Value {
                of: "beta".into(),
                is: "beta-final".into()
            })
        );
        assert_eq!(
            e("appears list_item \"a b.txt\""),
            Some(Expect::Appears("a b.txt".into()))
        );
        assert_eq!(
            e("appears Total is 5"),
            Some(Expect::Appears("Total is 5".into()))
        );
        // The phrase is kept for judging an Unexpected change.
        assert_eq!(
            ExpectSpec::parse(Some(&json!("value Display = 84"))).raw["phrase"],
            "84"
        );
    }

    #[test]
    fn an_unknown_expectation_is_kept_but_not_checked() {
        let e = ExpectSpec::parse(Some(&json!({"kind": "sparkles", "phrase": "x"})));
        assert_eq!(e.expect, None);
        assert_eq!(e.raw["kind"], "sparkles");
    }

    #[test]
    fn bad_calls_say_what_is_wrong() {
        assert!(
            parse("act", &json!({"verb": "press"}))
                .unwrap_err()
                .contains("control")
        );
        assert!(
            parse("act", &json!({"control": 1, "verb": "set_text"}))
                .unwrap_err()
                .contains("text")
        );
        assert!(
            parse("teleport", &json!({}))
                .unwrap_err()
                .contains("no tool")
        );
        assert!(parse("point", &json!({"x": 2000, "y": 5})).is_err());
        assert!(
            parse("done", &json!({"summary": "ok"}))
                .unwrap_err()
                .contains("evidence")
        );
    }

    #[test]
    fn a_point_with_a_control_and_a_position_goes_by_the_control() {
        let a = parse(
            "point",
            &json!({"control": 45, "name": "Archive", "x": 473, "y": 171, "gesture": "double_click"}),
        )
        .unwrap();
        assert!(
            matches!(
                a.action,
                Action::Point {
                    at: Spot::Control(45),
                    gesture: Gesture::DoubleClick,
                    ..
                }
            ),
            "{a:?}"
        );
    }

    #[test]
    fn numbers_given_as_text_or_floats_are_taken() {
        let c = parse(
            "act",
            &json!({"control": "7", "verb": "press", "expect": {}}),
        )
        .unwrap();
        assert_eq!(c.action.control(), Some(7));
        let c = parse(
            "act",
            &json!({"control": 7.0, "verb": "press", "expect": {}}),
        )
        .unwrap();
        assert_eq!(c.action.control(), Some(7));
    }

    #[test]
    fn live_types_are_upper_case_and_property_names_untouched() {
        let t = upper_case_types(crate::mind::work_tools());
        let action = &t[0]["parameters"]["properties"]["actions"];
        assert_eq!(action["type"], "ARRAY");
        let p = &action["items"]["properties"];
        assert_eq!(p["control"]["type"], "INTEGER");
        // Enum values stay as written, and every tool has a schema.
        assert_eq!(p["verb"]["enum"][0], "press");
        assert!(t.iter().all(|t| t["parameters"]["type"] == "OBJECT"));
        let t = upper_case_types(crate::mind::plan_tools());
        assert!(t.iter().all(|t| t["parameters"]["type"] == "OBJECT"));
    }
}
