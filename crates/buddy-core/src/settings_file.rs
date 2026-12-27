//! Changing `buddy.toml` from Buddy's own settings: only the values that
//! changed are rewritten, so the person's comments, order and everything
//! else in the file stay as they are.

use std::path::Path;

use crate::Config;
use crate::config::{ConfigError, DEFAULT_TOML};

/// The file's text with every setting that differs between what it says now
/// and `new` changed. Err: the text can't be changed safely.
pub fn edited(text: &str, new: &Config) -> Result<String, String> {
    let origin = Path::new("buddy.toml");
    let old = Config::from_toml(text, origin).map_err(|e| e.to_string())?;
    let (old, wanted) = (table(&old)?, table(new)?);
    let mut out = text.to_owned();
    for (section, values) in &wanted {
        let Some(values) = values.as_table() else {
            continue;
        };
        for (key, v) in values {
            let had = old.get(section).and_then(|s| s.get(key));
            if had != Some(v) {
                out = set(&out, section, key, &v.to_string());
            }
        }
    }
    // Read back before anything is written: the file must say exactly `new`.
    match Config::from_toml(&out, origin) {
        Ok(c) if c == *new => Ok(out),
        Ok(_) => Err("the change didn't come out right; nothing was saved".into()),
        Err(e) => Err(e.to_string()),
    }
}

fn table(c: &Config) -> Result<toml::Table, String> {
    toml::Table::try_from(c).map_err(|e| e.to_string())
}

/// `text` with `key` in `[section]` set to `value` (as TOML).
fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let header = format!("[{section}]");
    let is_header = |l: &str| {
        let l = l.trim_start();
        l.starts_with('[') && !l.starts_with("[[") && l.contains(']')
    };
    let Some(at) = lines.iter().position(|l| {
        let l = l.trim_start();
        l.strip_prefix(header.as_str())
            .is_some_and(|rest| rest.trim_start().is_empty() || rest.trim_start().starts_with('#'))
    }) else {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push(header);
        lines.push(format!("{key} = {value}"));
        return lines.join(nl) + nl;
    };
    let mut i = at + 1;
    while i < lines.len() && !is_header(&lines[i]) {
        let named = lines[i]
            .split_once('=')
            .is_some_and(|(k, _)| k.trim() == key);
        // A value may run over several lines (a list).
        let end = i + span(&lines[i..]);
        if named {
            let after = comment(&lines[end - 1]);
            lines.splice(i..end, [format!("{key} = {value}{after}")]);
            return lines.join(nl) + nl;
        }
        i = end;
    }
    lines.insert(at + 1, format!("{key} = {value}"));
    lines.join(nl) + nl
}

/// How many lines the entry starting at `lines[0]` takes: until its square
/// brackets close.
fn span(lines: &[String]) -> usize {
    let mut depth = 0i32;
    for (n, l) in lines.iter().enumerate() {
        if n == 0 && (l.trim_start().starts_with('#') || !l.contains('=')) {
            return 1;
        }
        for (_, c) in outside_strings(l) {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            }
        }
        if depth <= 0 {
            return n + 1;
        }
    }
    lines.len()
}

/// The comment at the end of a line, with the space before it.
fn comment(line: &str) -> String {
    match outside_strings(line).find(|(_, c)| *c == '#') {
        Some((i, _)) => {
            let start = line[..i].trim_end().len();
            line[start..].to_owned()
        }
        None => String::new(),
    }
}

/// The characters of a line that are not inside quotes, up to and with the
/// `#` of a comment.
fn outside_strings(line: &str) -> impl Iterator<Item = (usize, char)> + '_ {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut over = false;
    line.char_indices().filter(move |&(_, c)| {
        if over {
            return false;
        }
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if c == '\\' && q == '"' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
                false
            }
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                false
            }
            None => {
                over = c == '#';
                true
            }
        }
    })
}

/// Saves `new` in the settings file (made with every comment if there is
/// none). The old file stays whole until the new one is ready.
pub fn save(path: &Path, new: &Config) -> Result<(), String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_TOML.to_owned(),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            }
            .to_string());
        }
    };
    let text = edited(&text, new)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let ready = path.with_extension("toml.new");
    std::fs::write(&ready, text).map_err(|e| e.to_string())?;
    std::fs::rename(&ready, path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Motion, TalkKey};

    #[test]
    fn only_what_changed_is_rewritten() {
        let text = "# mine\r\n[voice]\r\n  # talk\r\ntalk_key = \"right_ctrl\" # my key\r\n\r\n[log]\r\nlevel = \"debug\"\r\n";
        let mut c = Config::from_toml(text, Path::new("x")).unwrap();
        c.voice.talk_key = TalkKey::RightShift;
        let out = edited(text, &c).unwrap();
        assert_eq!(out, text.replace("right_ctrl", "right_shift"));
        assert_eq!(edited(&out, &c).unwrap(), out, "nothing left to change");
    }

    #[test]
    fn lists_missing_keys_and_missing_sections() {
        let text = "[privacy]\nprivate = [\n  \"a # b\", # one\n  \"c]\",\n]\n[hotkeys]\nstop = \"Pause\"\n";
        let mut c = Config::from_toml(text, Path::new("x")).unwrap();
        c.privacy.private = vec!["MyBank.exe".into(), "say \"hi\"".into()];
        c.mouse.motion = Motion::Instant;
        c.log.level = crate::LogLevel::Warn;
        let out = edited(text, &c).unwrap();
        assert!(out.contains("stop = \"Pause\""), "{out}");
        assert_eq!(Config::from_toml(&out, Path::new("x")).unwrap(), c);
    }

    #[test]
    fn the_default_file_takes_every_kind_of_change() {
        let mut c = Config::default();
        c.privacy.private = vec!["MyBank.exe".into()];
        c.voice.keep_open_seconds = 30;
        c.voice.model = "gemini-live-1".into();
        c.bar.in_recordings = true;
        let out = edited(DEFAULT_TOML, &c).unwrap();
        assert_eq!(out.lines().count(), DEFAULT_TOML.lines().count());
        assert_eq!(Config::from_toml(&out, Path::new("x")).unwrap(), c);
    }

    #[test]
    fn a_file_from_buddy_1_0_still_loads() {
        let text = "[voice]\nstop_word = true\nstop_phrases = [\"halt\"]\n[brain]\ndecides = \
                    \"openrouter:a/b:free\"\nchecks = \"\"\n[memory]\nlearn = false\n";
        let mut c = Config::from_toml(text, Path::new("x")).unwrap();
        c.voice.enabled = false;
        let out = edited(text, &c).unwrap();
        assert_eq!(Config::from_toml(&out, Path::new("x")).unwrap(), c);
    }

    #[test]
    fn a_file_that_cant_be_read_is_left_alone() {
        assert!(edited("[voice]\nmodl = 1\n", &Config::default()).is_err());
    }
}
