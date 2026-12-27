//! `buddy learn-try <notes> "request" ...` types each request to the learning
//! brain, without mouse, keyboard, windows or sound, and prints all it does.
//! What it holds back is written to `<notes>/held.txt`, and it waits for
//! `<notes>/answer.txt`: a person reads the command before it runs. At the end
//! it looks back and puts its notes right.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use buddy_core::Config;
use buddy_mind::{In, Learner, Mind, Out};
use tokio::sync::mpsc;

/// A request that is still going after this long has failed.
const LONGEST: Duration = Duration::from_secs(240);
const ANSWER_WITHIN: Duration = Duration::from_secs(400);

pub fn run(config: &Config, key: &str, notes: PathBuf, requests: &[String]) -> Result<(), String> {
    let mut mind = crate::brain::mind(config, key, &notes);
    mind.learner.as_mut().ok_or("no notes")?.without_hands = true;
    let mind = Arc::new(mind);
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let (to, input) = mpsc::unbounded_channel();
        let (tell, mut out) = mpsc::unbounded_channel();
        let running = tokio::spawn(mind.clone().run(input, tell));
        let mut all = 0;
        for r in requests {
            println!("\n### {r}");
            all += one(&mind, &to, &mut out, &notes, r).await?;
        }
        println!("\n### looking back");
        let began = Instant::now();
        for d in mind.review().await? {
            println!("  {d}");
        }
        println!(
            "  {:.1} s; {all} actions in all",
            began.elapsed().as_secs_f64()
        );
        let _ = to.send(In::Quit);
        let _ = running.await;
        Ok(())
    })
}

/// One request, until it is finished. Gives the number of actions.
async fn one(
    mind: &Mind,
    to: &mpsc::UnboundedSender<In>,
    out: &mut mpsc::UnboundedReceiver<Out>,
    notes: &Path,
    request: &str,
) -> Result<u32, String> {
    let _ = to.send(In::Text(request.to_owned()));
    let (began, mut waited) = (Instant::now(), Duration::ZERO);
    let (mut steps, mut said, mut tokens) = (0, String::new(), 0u64);
    let mut idle: Option<Instant> = None;
    let held = || mind.learner.as_ref().and_then(Learner::held);
    loop {
        if idle.is_some_and(|i| i.elapsed() > Duration::from_millis(1500)) {
            let Some(command) = held() else { break };
            println!("  says:  {}\n  HELD BACK:\n{command}\n", said.trim());
            said.clear();
            let asked = Instant::now();
            let answer = answered(notes, &command).await?;
            waited += asked.elapsed();
            println!("### {answer}");
            let _ = to.send(In::Text(answer));
            idle = None;
        }
        if began.elapsed() > LONGEST + waited {
            println!("  given up after {} s", LONGEST.as_secs());
            let _ = to.send(In::Stop);
            break;
        }
        let Ok(o) = tokio::time::timeout(Duration::from_millis(100), out.recv()).await else {
            continue;
        };
        let t = (began.elapsed() - waited).as_secs_f64();
        match o {
            None => return Err("the conversation ended".into()),
            Some(Out::Doing { name, args }) => {
                steps += 1;
                idle = None;
                let args = args.to_string().replace("\\n", "\n      ");
                println!("{t:>6.1}s  {name} {args}");
            }
            Some(Out::Did { ok, result }) => {
                println!("{t:>6.1}s     {} {result}", if ok { "ok" } else { "NO" });
            }
            Some(Out::Said(s)) => {
                said.push_str(&s);
                idle = None;
            }
            Some(Out::Tokens(n)) => tokens += n,
            Some(Out::Lost(why)) => return Err(format!("lost: {why}")),
            Some(Out::Reconnecting) => println!("{t:>6.1}s  (reconnecting)"),
            Some(Out::Idle { .. }) => idle = Some(Instant::now()),
            Some(_) => {}
        }
    }
    println!(
        "  says:  {}\n  finished {:.1} s, {steps} actions, {tokens} tokens",
        said.trim(),
        (began.elapsed() - waited).as_secs_f64()
    );
    Ok(steps)
}

async fn answered(notes: &Path, command: &str) -> Result<String, String> {
    let file = notes.join("answer.txt");
    std::fs::write(notes.join("held.txt"), command).map_err(|e| e.to_string())?;
    let began = Instant::now();
    while began.elapsed() < ANSWER_WITHIN {
        if let Ok(a) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            return Ok(a.trim().to_owned());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Err("nobody answered".into())
}
