//! Reading as text: a web page, a file or a folder, whole and in parts,
//! where looking at the screen would show a piece at a time.

use std::time::Duration;

/// Some sites refuse a program that doesn't say it is one.
const AS: [(&str, &str); 1] = [("User-Agent", "desktop-assistant/1.0")];
/// The most characters given at once.
const PART: usize = 7000;

/// Part `part` (from 1) of what is at a web address or a full path.
pub async fn read(what: &str, part: usize) -> Result<String, String> {
    let what = what.trim();
    let text = if what.starts_with("https://") || what.starts_with("http://") {
        let a = buddy_win::http::get(what, &AS, Duration::from_secs(20))
            .await
            .map_err(|e| e.to_string())?;
        if !(200..300).contains(&a.status) {
            return Err(format!(
                "the site answered {}: no such page, or not for programs",
                a.status
            ));
        }
        page_text(&a.body)
    } else {
        file(std::path::Path::new(what))?
    };
    piece(&text, part)
}

/// Part `part` (from 1) of a text that can be too long to give at once.
pub fn piece(text: &str, part: usize) -> Result<String, String> {
    let all: Vec<char> = text.chars().collect();
    let parts = all.len().div_ceil(PART).max(1);
    let part = part.clamp(1, parts);
    let some: String = all.iter().skip((part - 1) * PART).take(PART).collect();
    if some.trim().is_empty() {
        return Err("there is no text in it; it may only show in a browser".into());
    }
    Ok(format!("Part {part} of {parts}:\n{some}"))
}

/// What others asked about something and the answers they were given, from the
/// question sites that may be read by programs.
pub async fn search(words: &str) -> Result<String, String> {
    let q: String = words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("%20");
    let mut out = String::new();
    let mut last = String::new();
    for site in ["superuser", "stackoverflow"] {
        let url = format!(
            "https://api.stackexchange.com/2.3/search/excerpts?order=desc&sort=relevance&pagesize=6&q={q}&site={site}"
        );
        match buddy_win::http::get(&url, &AS, Duration::from_secs(15)).await {
            Ok(a) => {
                let v: serde_json::Value = serde_json::from_str(&a.body).unwrap_or_default();
                for i in v["items"].as_array().into_iter().flatten() {
                    let s =
                        |k: &str| page_text(i[k].as_str().unwrap_or_default()).replace('\n', " ");
                    out += &format!(
                        "- {} (https://{site}.com/q/{}): {}\n",
                        s("title"),
                        i["question_id"],
                        s("excerpt")
                    );
                }
            }
            Err(e) => last = e.to_string(),
        }
    }
    if out.is_empty() {
        return Err(format!(
            "nothing was found; try two to four other words. {last}"
        ));
    }
    Ok(out)
}

fn file(path: &std::path::Path) -> Result<String, String> {
    if !path.is_absolute() {
        return Err("give a web address or a full path".into());
    }
    if path.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(path)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| {
                let size = e.metadata().ok().filter(|m| m.is_file());
                let size = size.map_or("folder".into(), |m| format!("{} bytes", m.len()));
                format!("{} ({size})", e.file_name().to_string_lossy())
            })
            .collect();
        names.sort();
        return Ok(format!(
            "{} things in this folder:\n{}",
            names.len(),
            names.join("\n")
        ));
    }
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > 5_000_000 {
        return Err("that file is too large to read".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let wide: Vec<u16> = wide
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return Ok(String::from_utf16_lossy(&wide));
    }
    if bytes.iter().take(4000).any(|b| *b == 0) {
        return Err("that file isn't text; open it to see it".into());
    }
    Ok(String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .to_owned())
}

/// The words of a page, without its code.
fn page_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out += &rest[..i];
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |e| &r[e + 3..]);
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        let end = rest.find('>').map_or(rest.len(), |e| e + 1);
        rest = &rest[end..];
        if ["script", "style", "svg", "noscript", "head"].contains(&name.as_str()) {
            let close = format!("</{name}");
            let low = rest.to_ascii_lowercase();
            rest = low.find(&close).map_or("", |e| &rest[e..]);
            continue;
        }
        let inline = [
            "a", "/a", "b", "/b", "i", "/i", "em", "/em", "strong", "/strong", "span", "/span",
            "code", "/code",
        ];
        if !inline.contains(&name.as_str()) {
            out.push('\n');
        }
    }
    out += rest;
    for (a, b) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(a, b);
    }
    let lines = out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
    lines
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_its_words() {
        let html = "<html><head><title>T</title></head><body><script>if(a<b){x()}</script>\
                    <h1>Trim &amp; cut</h1><p>Drag the <b>handle</b>.</p><!-- no --><p>Done</body>";
        assert_eq!(page_text(html), "Trim & cut\nDrag the handle.\nDone");
    }
}
