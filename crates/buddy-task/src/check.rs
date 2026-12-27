//! Whether a step of a task is done, observed by Buddy itself (PLAN.md
//! §4.5). When the mind plans, each subgoal carries a condition Buddy can
//! look at: something shown, no longer shown, a window, a value, or what the
//! PC answers to a question that changes nothing. Buddy looks after the
//! work; the brain's word never counts as proof.
//!
//! Two kinds of condition prove nothing by being true, and go to the
//! independent judge instead: one that already held before any work, and one
//! that can only be said in words ("the picture is rotated").

use buddy_see::hands::has_phrase;
use serde_json::{Value, json};

use crate::engine::{clip, one_space, shown_texts};
use crate::safety::{self, CommandVerdict};
use crate::world::{View, World};

/// A condition, as the mind gave it.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Check {
    /// Text shown in the front window.
    Shown(String),
    /// Text Buddy saw during the task and that no longer shows where it was.
    Gone(String),
    /// The front window's title holds this.
    Window(String),
    /// A control's value.
    Value { name: String, text: String },
    /// What the PC answers to a command that changes nothing holds this.
    Output { command: String, text: String },
    /// Only words say it: judged by an independent look.
    #[default]
    Judged,
}

/// What Buddy saw when it looked.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub holds: bool,
    /// What was observed, for the brain, the judge and the log.
    pub what: String,
}

pub fn schema() -> Value {
    let s = || json!({"type": "string"});
    json!({"type": "object", "description": "The condition Buddy itself will look at to know this subgoal is done. It must be false now and true once the work is done.",
        "properties": {
            "kind": {"type": "string", "enum": ["shown", "gone", "window", "value", "output", "judged"]},
            "text": s(),
            "name": {"type": "string", "description": "For value: the control's name."},
            "command": {"type": "string", "description": "For output: a command that only reads."}},
        "required": ["kind"]})
}

impl Check {
    /// The condition from the mind's call. One that lacks a part it needs is
    /// judged from its words instead, so a slip never blocks a plan.
    pub fn read(v: Option<&Value>) -> Self {
        let Some(v) = v else {
            return Self::Judged;
        };
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .map(|t| t.trim().trim_matches('"').trim().to_owned())
                .filter(|t| !t.is_empty())
        };
        let kind = s("kind").unwrap_or_default().to_lowercase();
        match (kind.as_str(), s("text"), s("name"), s("command")) {
            ("shown", Some(t), ..) => Self::Shown(t),
            ("gone", Some(t), ..) => Self::Gone(t),
            ("window", Some(t), ..) => Self::Window(t),
            ("value", Some(text), Some(name), _) => Self::Value { name, text },
            ("output", Some(text), _, Some(command)) => Self::Output { command, text },
            _ => Self::Judged,
        }
    }

    /// The condition as kept in memory (empty for a judged one).
    pub fn to_text(&self) -> String {
        match self {
            Self::Shown(t) => json!({"kind": "shown", "text": t}).to_string(),
            Self::Gone(t) => json!({"kind": "gone", "text": t}).to_string(),
            Self::Window(t) => json!({"kind": "window", "text": t}).to_string(),
            Self::Value { name, text } => {
                json!({"kind": "value", "name": name, "text": text}).to_string()
            }
            Self::Output { command, text } => {
                json!({"kind": "output", "command": command, "text": text}).to_string()
            }
            Self::Judged => String::new(),
        }
    }

    pub fn from_text(s: &str) -> Self {
        Self::read(serde_json::from_str::<Value>(s).ok().as_ref())
    }

    /// The condition in words.
    pub fn describe(&self) -> String {
        match self {
            Self::Shown(t) => format!("\"{t}\" is shown"),
            Self::Gone(t) => format!("\"{t}\" is no longer shown"),
            Self::Window(t) => format!("the window in front is \"{t}\""),
            Self::Value { name, text } => format!("{name} holds \"{text}\""),
            Self::Output { command, text } => {
                format!("`{}` gives \"{text}\"", clip(command, 200))
            }
            Self::Judged => "an independent look".into(),
        }
    }

    /// Looks. `was_shown`: the programs in which the text of a `Gone` was
    /// seen earlier in this task: text that was never there, or another
    /// program in front, shows no removal.
    pub async fn look(&self, world: &mut dyn World, view: &View, was_shown: &[String]) -> Seen {
        let front = view.window.clone().unwrap_or_else(|| "no window".into());
        let not = |what: String| Seen { holds: false, what };
        if view.private && !matches!(self, Self::Output { .. }) {
            return not("the window in front is private".into());
        }
        match self {
            Self::Judged => not("only an independent look can tell".into()),
            Self::Shown(t) => match line_with(view, t) {
                Some(l) => Seen {
                    holds: true,
                    what: format!("\"{front}\" shows: {l}"),
                },
                None => not(format!("\"{t}\" isn't shown in \"{front}\"")),
            },
            Self::Gone(t) => {
                if line_with(view, t).is_some() {
                    not(format!("\"{t}\" still shows in \"{front}\""))
                } else if view
                    .app
                    .as_ref()
                    .is_some_and(|a| was_shown.iter().any(|w| w == a))
                    && !view.not_responding
                {
                    Seen {
                        holds: true,
                        what: format!("\"{t}\" was shown and is gone from \"{front}\""),
                    }
                } else {
                    not(format!(
                        "\"{t}\" isn't shown, but Buddy hasn't seen it in this program before"
                    ))
                }
            }
            Self::Window(t) => Seen {
                holds: view.window.as_deref().is_some_and(|w| has_phrase(w, t)),
                what: format!("the window in front is \"{front}\""),
            },
            Self::Value { name, text } => {
                let n = one_space(name).to_lowercase();
                let fields: Vec<_> = view
                    .controls
                    .iter()
                    .filter(|c| !c.password && one_space(&c.name).to_lowercase() == n)
                    .collect();
                if fields.is_empty() {
                    return not(format!("no control named \"{name}\" is on screen"));
                }
                let values: Vec<String> = fields
                    .iter()
                    .map(|c| one_space(c.value.as_deref().unwrap_or("")))
                    .collect();
                Seen {
                    holds: values.iter().any(|v| has_phrase(v, &one_space(text))),
                    what: format!("{name} holds \"{}\"", clip(&values.join("\", \""), 200)),
                }
            }
            Self::Output { command, text } => match world.read_only(command).await {
                Ok(out) => Seen {
                    holds: has_phrase(&one_space(&out), &one_space(text)),
                    what: format!("the PC answered: {}", clip(out.trim(), 600)),
                },
                Err(e) => not(format!("the look failed: {}", clip(&e, 200))),
            },
        }
    }
}

/// Whether `t` is shown in the window.
pub fn shows(view: &View, t: &str) -> bool {
    !view.private && line_with(view, t).is_some()
}

/// Whether `t` stands only in fields where text is entered. Such a field may
/// have held it from before (a dialog remembers what was last typed in it):
/// it shows a result only when Buddy put it there.
pub fn only_in_a_field(view: &View, t: &str) -> bool {
    let t = one_space(t);
    let entry = |c: &crate::world::Control| matches!(c.role.as_str(), "edit" | "combo_box");
    let held: Vec<String> = view
        .controls
        .iter()
        .filter(|c| entry(c))
        .flat_map(|c| [Some(c.name.clone()), c.value.clone()])
        .flatten()
        .map(|v| one_space(&v))
        .collect();
    held.iter().any(|h| has_phrase(h, &t))
        && !view.window.iter().any(|w| has_phrase(w, &t))
        && !view.controls.iter().filter(|c| !entry(c)).any(|c| {
            has_phrase(&c.name, &t) || c.value.as_deref().is_some_and(|v| has_phrase(v, &t))
        })
        && !view
            .texts
            .iter()
            .map(|x| one_space(x))
            .any(|x| has_phrase(&x, &t) && !held.iter().any(|h| h.contains(&x) || x.contains(h)))
}

/// The first shown text that holds `t` as a whole phrase.
fn line_with(view: &View, t: &str) -> Option<String> {
    let t = one_space(t);
    shown_texts(view)
        .into_iter()
        .find(|l| has_phrase(l, &t))
        .map(|l| clip(&l, 200))
}

/// A look by command must change nothing, by PowerShell's own facts: one
/// that could isn't a look, and the condition is judged instead. Some(why)
/// when it was turned down.
pub async fn vet(world: &mut dyn World, check: &mut Check) -> Option<String> {
    let Check::Output { command, .. } = &*check else {
        return None;
    };
    let why = match safety::command_verdict(world, command).await {
        CommandVerdict::Go => return None,
        CommandVerdict::Refuse(why) => why,
        _ => "it isn't one that only reads".to_owned(),
    };
    *check = Check::Judged;
    Some(why)
}

/// `check` with a skill's parameters filled in (`{file}` becomes this
/// goal's file).
pub fn fill(check: &str, params: &[(String, String)]) -> Check {
    let Ok(mut v) = serde_json::from_str::<Value>(check) else {
        return Check::Judged;
    };
    let mut open = false;
    if let Some(o) = v.as_object_mut() {
        for x in o.values_mut() {
            if let Some(s) = x.as_str() {
                let mut s = s.to_owned();
                for (n, val) in params {
                    s = s.replace(&format!("{{{n}}}"), val);
                }
                *x = json!(s);
            }
        }
        // A parameter nobody gave a value for: the condition isn't known.
        open = params_in(check)
            .iter()
            .any(|p| !params.iter().any(|(n, _)| n == p));
    }
    if open {
        Check::Judged
    } else {
        Check::read(Some(&v))
    }
}

/// `check` with this task's values replaced by the skill's parameters, so
/// the next instance can fill its own.
pub fn generalize(check: &str, params: &[(String, String)]) -> String {
    let Ok(mut v) = serde_json::from_str::<Value>(check) else {
        return String::new();
    };
    let mut by_length: Vec<&(String, String)> = params.iter().collect();
    by_length.sort_by_key(|(_, val)| std::cmp::Reverse(val.len()));
    if let Some(o) = v.as_object_mut() {
        for (k, x) in o.iter_mut() {
            if k == "kind" {
                continue;
            }
            if let Some(s) = x.as_str() {
                let mut s = s.to_owned();
                for (n, val) in &by_length {
                    s = replace_ignoring_case(&s, val, &format!("{{{n}}}"));
                }
                *x = json!(s);
            }
        }
    }
    v.to_string()
}

fn replace_ignoring_case(s: &str, what: &str, with: &str) -> String {
    if what.trim().is_empty() {
        return s.to_owned();
    }
    let chars: Vec<char> = s.chars().collect();
    let want: Vec<String> = what.chars().map(|c| c.to_lowercase().collect()).collect();
    let (mut out, mut i) = (String::new(), 0);
    while i < chars.len() {
        let here = i + want.len() <= chars.len()
            && want
                .iter()
                .enumerate()
                .all(|(j, w)| chars[i + j].to_lowercase().collect::<String>() == *w);
        if here {
            out.push_str(with);
            i += want.len();
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The `{names}` in a kept check that read as parameters (words, not code).
fn params_in(check: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(check).unwrap_or_default();
    let mut out = Vec::new();
    for s in v
        .as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .filter_map(Value::as_str)
    {
        let mut rest = s;
        while let Some(a) = rest.find('{') {
            rest = &rest[a + 1..];
            if let Some(b) = rest.find('}') {
                let name = &rest[..b];
                if !name.is_empty()
                    && name.trim() == name
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || "_- ".contains(c))
                {
                    out.push(name.to_owned());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BoxFut;
    use crate::action::Action;
    use crate::world::{Control, Performed};

    struct Says(Result<String, String>);
    impl World for Says {
        fn look(&mut self) -> BoxFut<'_, Result<View, String>> {
            unreachable!()
        }
        fn perform<'a>(&'a mut self, _: &'a Action) -> BoxFut<'a, Performed> {
            unreachable!("a look does nothing")
        }
        fn person_idle(&self) -> std::time::Duration {
            unreachable!()
        }
        fn read_only<'a>(&'a mut self, _: &'a str) -> BoxFut<'a, Result<String, String>> {
            let r = self.0.clone();
            Box::pin(async move { r })
        }
    }

    fn view() -> View {
        View {
            window: Some("Inbox - Mail".into()),
            app: Some("mail.exe".into()),
            texts: vec!["Your message was sent.".into(), "April 2nd".into()],
            controls: vec![
                Control {
                    id: 1,
                    name: "Subject".into(),
                    value: Some("Lunch  on Friday".into()),
                    ..Default::default()
                },
                Control {
                    id: 2,
                    name: "PIN".into(),
                    value: Some("1234".into()),
                    password: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    fn look(c: &Check, v: &View, was: &[&str]) -> Seen {
        let was: Vec<String> = was.iter().map(|s| s.to_string()).collect();
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(c.look(&mut Says(Ok("a.txt\r\n b.txt".into())), v, &was))
    }

    #[test]
    fn a_condition_holds_only_when_it_is_observed() {
        let v = view();
        let holds = |c: Check| look(&c, &v, &[]).holds;
        assert!(holds(Check::Shown("message was sent".into())));
        assert!(
            !holds(Check::Shown("message was sen".into())),
            "whole words"
        );
        assert!(holds(Check::Window("Inbox".into())));
        assert!(!holds(Check::Window("Sent".into())));
        let value = |n: &str, t: &str| Check::Value {
            name: n.into(),
            text: t.into(),
        };
        assert!(holds(value("subject", "Lunch on Friday")));
        assert!(!holds(value("Subject", "Dinner")));
        assert!(!holds(value("PIN", "1234")), "a password is never read");
        let out = |t: &str| Check::Output {
            command: "x".into(),
            text: t.into(),
        };
        assert!(holds(out("b.txt")));
        assert!(!holds(out("c.txt")));
        assert!(!holds(Check::Judged));
        let private = View {
            private: true,
            ..view()
        };
        assert!(!look(&Check::Window("Inbox".into()), &private, &[]).holds);
    }

    #[test]
    fn gone_needs_the_text_to_have_been_there() {
        let v = view();
        let c = Check::Gone("Old draft".into());
        assert!(!look(&c, &v, &[]).holds, "never seen: shows nothing");
        assert!(!look(&c, &v, &["other.exe"]).holds, "seen elsewhere");
        assert!(look(&c, &v, &["mail.exe"]).holds);
        assert!(!look(&Check::Gone("April 2nd".into()), &v, &["mail.exe"]).holds);
    }

    #[test]
    fn a_condition_missing_a_part_is_judged_not_refused() {
        assert_eq!(Check::read(None), Check::Judged);
        for v in [
            json!({"kind": "shown"}),
            json!({"kind": "value", "text": "x"}),
            json!({"kind": "output", "command": "x"}),
            json!({"kind": "smells", "text": "x"}),
        ] {
            assert_eq!(Check::read(Some(&v)), Check::Judged, "{v}");
        }
    }

    #[test]
    fn a_learned_condition_fits_the_next_instance() {
        let p = |v: &[(&str, &str)]| -> Vec<(String, String)> {
            v.iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect()
        };
        let c = Check::Shown("Message to Sam Ali sent".into()).to_text();
        let g = generalize(&c, &p(&[("who", "sam"), ("full", "Sam Ali")]));
        assert!(g.contains("{full}") && !g.contains("Sam"), "{g}");
        assert_eq!(
            fill(&g, &p(&[("full", "Noor")])),
            Check::Shown("Message to Noor sent".into())
        );
        assert_eq!(fill(&g, &[]), Check::Judged, "no value, no condition");
        assert_eq!(fill("", &[]), Check::Judged);
        // Braces that are code stay as they are.
        let code = Check::Output {
            command: "Get-Process | Where-Object { $_.Id -eq 4 }".into(),
            text: "System".into(),
        };
        assert_eq!(fill(&code.to_text(), &[]), code);
        assert_eq!(Check::from_text(&code.to_text()), code);
    }
}
