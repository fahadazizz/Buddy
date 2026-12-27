//! The small new core of ONE_MIND.md, on its own while it is being proven.
//!
//! `buddy-mind` talks with the person: hold Right Ctrl and speak, or type a
//! line. `buddy-mind try <folder> "request" ...` speaks each request to it
//! with a computer voice, silently, and keeps what it saw in the folder; a
//! request starting with `+3` is said 3 seconds after the one before it
//! began, whether or not that is finished.

mod guard;
mod hands;
mod live;
mod mind;

use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use buddy_core::Chord;
use buddy_core::config::{TalkKey, Voice};
use buddy_win::audio::{Mic, MicConfig, MicFrame, Speaker, SpeakerConfig};
use buddy_win::hotkey::HotkeyThread;
use buddy_win::talk::{TalkConfig, TalkEvent, TalkKeyThread};
use mind::{In, Mind, Out, say};
use tokio::sync::mpsc;

const MODEL: &str = "gemini-4-live";
/// A try that is still going after this long is ended and counts as failed.
const LONGEST: Duration = Duration::from_secs(120);

fn main() {
    if let Err(e) = start() {
        eprintln!("buddy-mind: {e}");
        std::process::exit(1);
    }
}

fn start() -> Result<(), String> {
    if !buddy_win::ensure_per_monitor_v2() {
        return Err("the screen's scaling can't be read".into());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = buddy_win::secret::load("gemini")
        .map_err(|e| e.to_string())?
        .ok_or("no Gemini key is stored; add one with: buddy key set gemini")?;
    let settings = std::env::var_os("APPDATA")
        .map(|d| PathBuf::from(d).join("Buddy").join("buddy.toml"))
        .filter(|p| p.exists());
    let config = match settings {
        Some(p) => buddy_core::Config::load(&p).map_err(|e| e.to_string())?,
        None => buddy_core::Config::default(),
    };
    // The same lock as Buddy's: two of them would fight over the mouse.
    let _one = buddy_win::SingleInstance::acquire().map_err(|_| "Buddy is already running")?;
    buddy_win::presence::start().map_err(|e| e.to_string())?;
    buddy_win::pointer::set_travel(Some(250));

    let (to, input) = mpsc::unbounded_channel();
    let stop = to.clone();
    let _stop = HotkeyThread::spawn(config.hotkeys.stop, move |_| {
        buddy_win::halt::raise();
        let _ = stop.send(In::Stop);
    })
    .map_err(|e| e.to_string())?;

    let trying = args.first().is_some_and(|a| a == "try");
    let keep = args.get(1).filter(|_| trying).map(PathBuf::from);
    if let Some(k) = &keep {
        std::fs::create_dir_all(k).map_err(|e| e.to_string())?;
    }
    let mind = Arc::new(Mind {
        model: MODEL.into(),
        key: key.expose().to_owned(),
        hands: Arc::new(hands::Hands::new(&config.privacy.private)),
        guard: Default::default(),
        keep,
    });
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async move {
        let (tell, out) = mpsc::unbounded_channel();
        let running = tokio::spawn(mind.run(input, tell));
        if trying {
            tries(&to, out, &args[2..]).await?;
        } else {
            talk(&to, out, config.hotkeys.stop, &config.voice).await?;
        }
        let _ = to.send(In::Quit);
        running.await.map_err(|e| e.to_string())?
    })
}

fn loudest(pcm: &[i16]) -> u16 {
    pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0)
}

/// How loud the microphone was, for the person.
fn loudness(peak: u16) -> String {
    let percent = f64::from(peak) / 327.68;
    match peak {
        0..=2 => "the microphone gave no sound at all".into(),
        3..=600 => format!("very quiet, {percent:.1}%"),
        32_700.. => "too loud: parts of it are cut off, turn the microphone down".into(),
        _ => format!("loudness {percent:.0}%"),
    }
}

async fn talk(
    to: &mpsc::UnboundedSender<In>,
    mut out: mpsc::UnboundedReceiver<Out>,
    stop: Chord,
    voice: &Voice,
) -> Result<(), String> {
    let speaker = Speaker::start(SpeakerConfig::default()).map_err(|e| e.to_string())?;
    // The microphone is always open and what it hears is thrown away, but for
    // the last second: a talk starts at the press, a moment before it is known
    // to be one.
    #[derive(Default)]
    struct Ears {
        talking: bool,
        /// The loudest sample since the talk began.
        peak: u16,
        last: VecDeque<MicFrame>,
    }
    let ears = Arc::new(Mutex::new(Ears::default()));
    let (e, sound) = (ears.clone(), to.clone());
    let mic = Mic::start(MicConfig::default(), move |f| {
        let mut e = e.lock().unwrap();
        let peak = loudest(&f.pcm);
        if e.talking {
            e.peak = e.peak.max(peak);
            let _ = sound.send(In::Sound(f.pcm));
        } else {
            e.last.push_back(f);
            if e.last.len() > 50 {
                e.last.pop_front();
            }
        }
    })
    .map_err(|e| e.to_string())?;
    let key = TalkConfig {
        key: match voice.talk_key {
            TalkKey::RightCtrl => buddy_win::talk::TalkKey::RightCtrl,
            TalkKey::RightShift => buddy_win::talk::TalkKey::RightShift,
        },
        hold: Duration::from_millis(u64::from(voice.talk_hold_ms)),
        ..TalkConfig::default()
    };
    std::thread::sleep(Duration::from_millis(1500));
    let quiet = ears
        .lock()
        .unwrap()
        .last
        .iter()
        .map(|f| loudest(&f.pcm))
        .max();
    println!(
        "Microphone check: {}",
        quiet.map_or("no sound arrives at all".into(), loudness)
    );
    let keys = to.clone();
    let _talk = TalkKeyThread::start(key, move |event| match event {
        TalkEvent::Start { pressed_at } => {
            println!("  (listening)");
            let from = pressed_at - Duration::from_millis(200);
            let mut e = ears.lock().unwrap();
            let _ = keys.send(In::Speak);
            for f in std::mem::take(&mut e.last) {
                if f.captured_at >= from {
                    let _ = keys.send(In::Sound(f.pcm));
                }
            }
            e.talking = true;
            e.peak = 0;
        }
        TalkEvent::End { .. } => {
            // People let go while the last word still sounds.
            let (ears, keys) = (ears.clone(), keys.clone());
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(350));
                let mut e = ears.lock().unwrap();
                e.talking = false;
                println!("  (sent; {})", loudness(e.peak));
                let _ = keys.send(In::Spoken);
            });
        }
        TalkEvent::Cancel => {
            ears.lock().unwrap().talking = false;
            let _ = keys.send(In::Spoken);
            let _ = keys.send(In::Stop);
        }
    })
    .map_err(|e| e.to_string())?;
    let typed = to.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if !line.trim().is_empty() {
                let _ = typed.send(In::Text(line));
            }
        }
    });
    println!(
        "Buddy's new brain is ready. Microphone: {}\n\n\
         Talk:  hold {} and speak, let go when you have finished.\n\
         Type:  write here and press Enter.\n\
         Stop:  {stop}\n\
         End:   Ctrl+C here.\n",
        mic.info().device.name,
        match voice.talk_key {
            TalkKey::RightCtrl => "Right Ctrl",
            TalkKey::RightShift => "Right Shift",
        }
    );
    let mut speaking = false;
    let began = Instant::now();
    while let Some(o) = out.recv().await {
        if speaking && !matches!(o, Out::Said(_) | Out::Voice(_) | Out::Tokens(_)) {
            println!();
            speaking = false;
        }
        match o {
            Out::Voice(b) => speaker.play_bytes(&b),
            Out::Hush => speaker.flush(),
            Out::Heard(t) => println!("  you: {}", t.trim()),
            // Its words come in pieces: one line for all of them.
            Out::Said(t) => {
                if !std::mem::replace(&mut speaking, true) {
                    print!("  buddy: ");
                }
                print!("{t}");
                let _ = std::io::stdout().flush();
            }
            Out::Doing(d) => println!("    > {:.0}s {d}", began.elapsed().as_secs_f64()),
            Out::Did(d) => println!("      {d}"),
            Out::Problem(p) => println!("  ({p})"),
            Out::Tokens(_) | Out::Idle => {}
        }
    }
    Ok(())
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
                Some(Out::Doing(d)) => {
                    steps += 1;
                    first.get_or_insert(t);
                    idle = None;
                    println!("{t:>6.1}s  {d}");
                }
                Some(Out::Did(d)) => println!("{t:>6.1}s     {d}"),
                Some(Out::Said(s)) => {
                    said.push_str(&s);
                    idle = None;
                }
                Some(Out::Heard(s)) => heard.push_str(&s),
                Some(Out::Tokens(n)) => tokens += n,
                Some(Out::Problem(p)) => println!("{t:>6.1}s  ({p})"),
                Some(Out::Idle) => idle = Some(Instant::now()),
                Some(Out::Voice(_) | Out::Hush) => {}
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
