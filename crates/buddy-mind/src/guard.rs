//! What can't be taken back waits for the person. The AI says what each
//! action causes and to what; this holds it until the person has answered,
//! whatever the AI thinks. An answer is about one thing, not about one click:
//! it lasts until that is done, whichever way it takes.

use std::time::{Duration, Instant};

use serde_json::Value;

/// What an action causes, as the AI must say with each one.
pub const EFFECTS: [&str; 6] = ["nothing", "sends", "pays", "deletes", "installs", "account"];

/// Words on what is clicked that make it one of those even when the AI says
/// it causes nothing.
const WORDS: [(&str, &str); 16] = [
    ("delete", "deletes"),
    ("remove", "deletes"),
    ("erase", "deletes"),
    ("discard", "deletes"),
    ("uninstall", "installs"),
    ("install", "installs"),
    ("send", "sends"),
    ("post", "sends"),
    ("publish", "sends"),
    ("submit", "sends"),
    ("pay", "pays"),
    ("buy", "pays"),
    ("purchase", "pays"),
    ("order", "pays"),
    ("subscribe", "pays"),
    ("sign out", "account"),
];

/// How often, and for how long, one answer lets the AI try.
const TRIES: u32 = 3;
const LASTS: Duration = Duration::from_secs(180);

/// Something that would happen, and to what.
#[derive(Debug)]
struct Matter {
    effect: String,
    thing: String,
    since: Instant,
    tries: u32,
    /// The AI has seen the screen since its last try.
    seen: bool,
    /// It may have been a wrong label: nothing to ask, if the AI says so.
    doubted: bool,
}

#[derive(Debug, Default)]
pub struct Guard {
    /// Waits for the person's answer.
    asked: Option<Matter>,
    /// They have answered about it.
    answered: Option<Matter>,
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether two names are of one thing: all words of one are in the other.
fn same(a: &str, b: &str) -> bool {
    let (a, b) = (words(a), words(b));
    !a.is_empty()
        && !b.is_empty()
        && (a.iter().all(|w| b.contains(w)) || b.iter().all(|w| a.contains(w)))
}

/// What this action causes that needs the person's yes.
fn serious(name: &str, args: &Value) -> Option<String> {
    let text = |k: &str| args[k].as_str().unwrap_or_default().to_lowercase();
    let effect = text("effect");
    if EFFECTS[1..].contains(&effect.as_str()) {
        return Some(effect);
    }
    match name {
        // Opening a menu on something, or a field to write in, does nothing yet.
        "click" if !["right", "none"].contains(&text("button").as_str()) => {
            let target = format!(" {} ", words(&text("target")).join(" "));
            WORDS
                .iter()
                .find(|(w, _)| target.contains(&format!(" {w} ")))
                .map(|(_, e)| (*e).to_owned())
        }
        "press" => text("keys")
            .replace(['+', ' '], "\n")
            .lines()
            .any(|k| k == "delete" || k == "del")
            .then(|| "deletes".into()),
        _ => None,
    }
}

impl Guard {
    /// The person said something.
    pub fn person_spoke(&mut self) {
        match self.asked.take() {
            Some(m) => self.answered = Some(m),
            // An answer the AI has acted on was a yes, and lasts. One it
            // hasn't may have been a no.
            None => self.answered = self.answered.take().filter(|m| m.tries < TRIES),
        }
    }

    /// Whether something waits for the person's answer.
    pub fn asking(&self) -> bool {
        self.asked.is_some()
    }

    /// The person stopped everything: nothing is asked or allowed any more.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The AI is shown the screen.
    pub fn shown(&mut self) {
        if let Some(m) = &mut self.answered {
            m.seen = true;
        }
    }

    /// Err: not now, and what the AI must do first.
    pub fn check(&mut self, name: &str, args: &Value) -> Result<(), String> {
        let Some(effect) = serious(name, args) else {
            self.asked.take_if(|m| m.doubted);
            return Ok(());
        };
        // A yes to deleting is never a yes to deleting past the Recycle Bin.
        let keys = args["keys"].as_str().unwrap_or_default().to_lowercase();
        if name == "press" && keys.contains("shift") && keys.contains("del") {
            return Err(
                "that deletes for good, past the Recycle Bin, which you never do. Use Delete \
                 alone; if that doesn't work, say so."
                    .into(),
            );
        }
        let thing = args["thing"].as_str().unwrap_or_default();
        if words(thing).is_empty() {
            return Err(
                "held back. Do it again and say in `thing` what exactly it happens to, by \
                        the name the screen shows."
                    .into(),
            );
        }
        let lasting = |m: &&mut Matter| m.tries > 0 && m.since.elapsed() < LASTS;
        if let Some(m) = self.answered.as_mut().filter(lasting)
            && m.effect == effect
        {
            if !same(&m.thing, thing) {
                return Err(format!(
                    "the person was asked about \"{}\", not about this. If they agreed, do it to \
                     that, by that name.",
                    m.thing
                ));
            }
            if !m.seen {
                return Err("you have just done that. Look at the screen first".into());
            }
            m.tries -= 1;
            m.seen = false;
            return Ok(());
        }
        let mut plain = args.clone();
        plain["effect"] = "nothing".into();
        let doubted = name == "click" && serious(name, &plain).is_none();
        self.asked = Some(Matter {
            effect,
            thing: thing.to_owned(),
            since: Instant::now(),
            tries: TRIES,
            seen: true,
            doubted,
        });
        if doubted {
            return Err(
                "held back. Does this click by itself really do that? If it only selects \
                        or opens something, its effect is nothing: do it again saying so. If it \
                        really does it, ask the person first, in one short question that names \
                        exactly what will happen and to what."
                    .into(),
            );
        }
        Err(
            "held back until the person agrees. Ask them now, in one short question that names \
             exactly what will happen and to what. Do it only if they say yes, and only that."
                .into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn one_answer_is_about_one_thing_until_it_is_done() {
        let key = |thing: &str| json!({"keys": "Delete", "effect": "deletes", "thing": thing});
        let icon = json!({"target": "delete icon", "effect": "nothing", "thing": "old.html"});
        let mut g = Guard::default();
        assert!(g.check("press", &key("")).is_err(), "it must say what");
        assert!(g.check("click", &icon).is_err());
        assert!(g.check("click", &icon).is_err(), "asking is not an answer");
        g.person_spoke();
        assert!(g.check("press", &key("plan.txt")).is_err(), "another thing");
        assert!(g.check("press", &key("old.html")).is_ok(), "another way");
        assert!(
            g.check("press", &key("old.html")).is_err(),
            "not twice without looking"
        );
        g.shown();
        let good = json!({"keys": "Shift + Delete", "effect": "deletes", "thing": "old.html"});
        assert!(g.check("press", &good).is_err(), "never for good");
        g.person_spoke();
        assert!(
            g.check("click", &icon).is_ok(),
            "it didn't work, and they said something else: no second question"
        );
        g.shown();
        assert!(g.check("click", &icon).is_ok());
        g.shown();
        assert!(g.check("click", &icon).is_err(), "then it asks again");
    }

    #[test]
    fn a_wrong_label_and_a_stop_leave_no_question() {
        let mut g = Guard::default();
        let wrong = json!({"target": "the file", "effect": "deletes", "thing": "old.html"});
        assert!(g.check("click", &wrong).is_err());
        let right = json!({"target": "the file", "effect": "nothing"});
        assert!(g.check("click", &right).is_ok());
        assert!(!g.asking(), "it only selects the file");
        let icon = json!({"target": "delete icon", "effect": "nothing", "thing": "old.html"});
        assert!(g.check("click", &icon).is_err());
        assert!(g.asking());
        g.clear();
        g.person_spoke();
        assert!(g.check("click", &icon).is_err(), "a stop is not a yes");
    }

    #[test]
    fn a_no_does_not_wait_around() {
        let icon = json!({"target": "delete icon", "effect": "nothing", "thing": "old.html"});
        let mut g = Guard::default();
        assert!(g.check("click", &icon).is_err());
        g.person_spoke(); // "No, keep it."
        g.person_spoke(); // Something else.
        assert!(g.check("click", &icon).is_err());
    }

    #[test]
    fn a_request_is_not_an_answer_and_a_wrong_label_does_not_help() {
        let mut g = Guard::default();
        g.person_spoke();
        for (name, args) in [
            (
                "press",
                json!({"keys": "Shift + Delete", "effect": "nothing", "thing": "a"}),
            ),
            (
                "click",
                json!({"target": "Delete button", "effect": "nothing", "thing": "a"}),
            ),
            (
                "click",
                json!({"target": "Send", "effect": "nothing", "thing": "a"}),
            ),
            (
                "type",
                json!({"text": "hi", "enter": true, "effect": "sends", "thing": "a"}),
            ),
        ] {
            assert!(g.check(name, &args).is_err(), "{name} {args}");
        }
        for (name, args) in [
            ("click", json!({"target": "posts tab", "effect": "nothing"})),
            (
                "click",
                json!({"target": "old notes, to delete", "button": "right", "effect": "nothing"}),
            ),
            ("press", json!({"keys": "Enter", "effect": "nothing"})),
        ] {
            assert!(g.check(name, &args).is_ok(), "{name} {args}");
        }
    }
}
