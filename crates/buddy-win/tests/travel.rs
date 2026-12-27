//! The pointer really travels: watched on the real screen from beside it, as
//! a person would see it. Moves the mouse for about two seconds, presses
//! nothing.
//!
//! cargo test -p buddy-win --test travel -- --ignored --nocapture

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use buddy_core::Point;
use buddy_win::{halt::Mark, pointer, presence};

#[test]
#[ignore = "moves the real mouse; hands off for two seconds"]
fn the_pointer_is_seen_on_its_way() {
    assert!(buddy_win::per_monitor_v2() || std::env::var_os("ANY_DPI").is_some());
    // Buddy moves nothing while it can't tell the person's mouse from its own.
    presence::start().unwrap();
    pointer::set_travel(Some(100));
    // The person comes first: wait until their hands are off for 1.5 s.
    let quiet = (0..40).any(|_| {
        let from = presence::now();
        std::thread::sleep(Duration::from_millis(1500));
        !presence::active_since(from)
    });
    assert!(quiet, "the mouse or keyboard was in use for a minute");
    let home = pointer::position();
    for to in [Point { x: 1000, y: 550 }, Point { x: 250, y: 300 }, home] {
        let from = pointer::position();
        let over = AtomicBool::new(false);
        let began = Instant::now();
        let seen = std::thread::scope(|s| {
            let watch = s.spawn(|| {
                let mut seen = vec![from];
                while !over.load(Ordering::SeqCst) {
                    let p = pointer::position();
                    if *seen.last().unwrap() != p {
                        seen.push(p);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                seen
            });
            let r = pointer::travel(to, Mark::now());
            over.store(true, Ordering::SeqCst);
            r.expect("nobody touched the mouse");
            watch.join().unwrap()
        });
        let took = began.elapsed();
        let end = pointer::position();
        let step = seen
            .windows(2)
            .map(|w| f64::from(w[1].x - w[0].x).hypot(f64::from(w[1].y - w[0].y)))
            .fold(0.0, f64::max);
        let far = f64::from(to.x - from.x).hypot(f64::from(to.y - from.y));
        println!(
            "{far:.0} px in {} ms, seen at {} places, longest step {step:.0} px",
            took.as_millis(),
            seen.len()
        );
        assert!((end.x - to.x).abs() <= 1 && (end.y - to.y).abs() <= 1);
        if far > 200.0 {
            assert!(seen.len() > 15 && step < far * 0.25, "it jumped");
        }
    }
}
