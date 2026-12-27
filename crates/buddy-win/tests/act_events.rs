//! Which input events pressing a control through UI Automation causes:
//! Windows itself may move the mouse for an older program's menu, and that
//! is Buddy's own doing, not a person's.
//!
//! cargo test -p buddy-win --test act_events -- --ignored --nocapture

use std::time::Duration;

use buddy_win::{Automation, Verb, presence};

/// Ends the Notepad this test opened and removes its file, however the test
/// ends.
struct Ends(std::process::Child, std::path::PathBuf);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
        let _ = std::fs::remove_file(&self.1);
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "opens Notepad on a temporary file"]
async fn what_pressing_a_classic_menu_sends() {
    assert!(buddy_win::ensure_per_monitor_v2());
    let file = std::env::temp_dir().join(format!("buddy-act-{}.txt", std::process::id()));
    std::fs::write(&file, "call the bank\r\npay rent").unwrap();
    let _notepad = Ends(
        std::process::Command::new("notepad.exe")
            .arg(&file)
            .spawn()
            .unwrap(),
        file.clone(),
    );
    let name = file.file_name().unwrap().to_string_lossy().into_owned();
    let mut found = None;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        found = buddy_win::display::visible_windows()
            .into_iter()
            .find(|w| w.title.contains(&name));
        if found.is_some() {
            break;
        }
    }
    let w = found.expect("the window");
    presence::start().unwrap();
    let ui = Automation::new();
    ui.bring_to_front(w.handle).await.expect("in front");
    for verb in [Verb::Press, Verb::Open] {
        let tree = ui.snapshot(w.handle).await.unwrap();
        for n in tree.nodes.iter().filter(|n| n.class == "Edit") {
            eprintln!(
                "text area: {:?} {:?} focusable {}",
                n.role, n.name, n.focusable
            );
        }
        let i = tree
            .nodes
            .iter()
            .position(|n| n.name == "File")
            .expect("a File menu");
        let from = presence::record_events();
        let t0 = presence::now();
        let r = ui.act(tree.id, i as u32, verb.clone()).await;
        let t1 = presence::now();
        tokio::time::sleep(Duration::from_millis(700)).await;
        eprintln!("{verb:?} -> {r:?}, call took {} ms", t1 - t0);
        for e in presence::events_since(from) {
            eprintln!(
                "  {:>5} ms after the call began: injected {} buddy {}",
                e.at as i64 - t0 as i64,
                e.injected,
                e.buddy
            );
        }
        let _ = buddy_win::input::press(
            w.handle,
            buddy_core::Chord::press("escape").unwrap(),
            buddy_win::halt::Mark::now(),
        );
        let _ = buddy_win::input::press(
            w.handle,
            buddy_core::Chord::press("escape").unwrap(),
            buddy_win::halt::Mark::now(),
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}
