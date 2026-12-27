//! `buddy try <folder> "request" ...` speaks each request to the brain with a
//! computer voice, silently, and keeps the pictures it saw in the folder; a
//! request starting with `+3` is said 3 seconds after the one before it
//! began, whether or not that is finished.
//! It uses this PC's mouse and keyboard.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use buddy_core::Config;
use buddy_mind::{In, Out, say};
use tokio::sync::mpsc;

/// A try that is still going after this long is ended and counts as failed.
const LONGEST: Duration = Duration::from_secs(120);

pub fn run(config: &Config, key: &str, keep: PathBuf, requests: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(&keep).map_err(|e| e.to_string())?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let (to, input) = mpsc::unbounded_channel();
        let stop = to.clone();
        let _stop = buddy_win::HotkeyThread::spawn(config.hotkeys.stop, move |_| {
            buddy_win::halt::raise();
            let _ = stop.send(In::Stop);
        })
        .map_err(|e| e.to_string())?;
        buddy_win::presence::start().map_err(|e| e.to_string())?;
        let mut mind = crate::brain::mind(config, key, &keep.join("memory"));
        mind.keep = Some(keep);
        let (tell, out) = mpsc::unbounded_channel();
        let running = tokio::spawn(Arc::new(mind).run(input, tell));
        let done = tries(&to, out, requests).await;
        let _ = to.send(In::Quit);
        let _ = running.await;
        done
    })
}

async fn tries(
    to: &mpsc::UnboundedSender<In>,
    mut out: mpsc::UnboundedReceiver<Out>,
    requests: &[String],
) -> Result<(), String> {
    let mut lines = Vec::new();
    for r in requests {
        let (after, text) = match r.strip_prefix('+').and_then(|r| r.split_once(' ')) {
            Some((s, t)) => (s.parse::<f64>().ok(), t),
            None => (None, r.as_str()),
        };
        let v = buddy_win::audio::synthesize(text).map_err(|e| e.to_string())?;
        let pcm = buddy_core::resample::resample(&v.pcm, v.rate, 16_000);
        lines.push((after, text.to_owned(), pcm));
    }
    // The first connection.
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut lines = lines.into_iter().peekable();
    while let Some((_, text, pcm)) = lines.next() {
        println!("\n### {text}");
        let began = Instant::now();
        let mut spoken = say(to, &pcm).await;
        let (mut first, mut steps, mut tokens) = (None, 0, 0u64);
        let (mut heard, mut said) = (String::new(), String::new());
        let mut idle: Option<Instant> = None;
        loop {
            if let Some((_, text, pcm)) =
                lines.next_if(|l| l.0.is_some_and(|s| began.elapsed().as_secs_f64() >= s))
            {
                println!(
                    "{:>6.1}s  ### meanwhile: {text}",
                    spoken.elapsed().as_secs_f64()
                );
                spoken = say(to, &pcm).await;
                idle = None;
            }
            // Quiet for a moment after its last word: finished.
            let waiting = lines.peek().is_some_and(|l| l.0.is_some());
            if !waiting && idle.is_some_and(|i| i.elapsed() > Duration::from_millis(1500)) {
                break;
            }
            if began.elapsed() > LONGEST {
                println!("  given up after {} s", LONGEST.as_secs());
                let _ = to.send(In::Stop);
                break;
            }
            let Ok(o) = tokio::time::timeout(Duration::from_millis(100), out.recv()).await else {
                continue;
            };
            let t = spoken.elapsed().as_secs_f64();
            match o {
                None => return Err("the conversation ended".into()),
                Some(Out::Doing { name, args }) => {
                    steps += 1;
                    first.get_or_insert(t);
                    idle = None;
                    println!("{t:>6.1}s  {name} {args}");
                }
                Some(Out::Did { result, .. }) => println!("{t:>6.1}s     {result}"),
                Some(Out::Said(s)) => {
                    said.push_str(&s);
                    idle = None;
                }
                Some(Out::Heard(s)) => heard.push_str(&s),
                Some(Out::Tokens(n)) => tokens += n,
                Some(Out::Lost(why)) => println!("{t:>6.1}s  (lost: {why})"),
                Some(Out::Reconnecting) => println!("{t:>6.1}s  (reconnecting)"),
                Some(Out::Idle { .. }) => idle = Some(Instant::now()),
                Some(_) => {}
            }
        }
        let end = idle.map_or(spoken.elapsed(), |i| i.duration_since(spoken));
        println!(
            "  heard: {}\n  said:  {}\n  first action {}, finished {:.1} s, {steps} actions, {tokens} tokens",
            heard.trim(),
            said.trim(),
            first.map_or("none".into(), |f| format!("{f:.1} s")),
            end.as_secs_f64()
        );
    }
    Ok(())
}
