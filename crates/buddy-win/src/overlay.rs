//! Buddy's own windows on top of everything (its bar): where they are, and
//! getting them out of the way of Buddy's hands and eyes.
//!
//! The bar lets every click through to what is under it, until the person's
//! own mouse is on it. So Buddy never clicks its own bar, never reads it, and
//! never takes it for the window in front.

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_TRANSPARENT,
};

use crate::display::Handle;

static OURS: [AtomicIsize; 4] = [const { AtomicIsize::new(0) }; 4];
/// How often Buddy's hands have asked the bar to step aside.
static ASIDE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn register(h: HWND) {
    for slot in &OURS {
        if slot
            .compare_exchange(0, h.0 as isize, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return;
        }
    }
}

pub(crate) fn unregister(h: HWND) {
    for slot in &OURS {
        let _ = slot.compare_exchange(h.0 as isize, 0, Ordering::SeqCst, Ordering::SeqCst);
    }
}

/// Whether this window is Buddy's own bar.
pub fn is_ours(h: Handle) -> bool {
    h.0 != 0 && OURS.iter().any(|s| s.load(Ordering::SeqCst) == h.0)
}

/// Lets clicks through to what is under `h`, or takes them.
pub(crate) fn let_through(h: HWND, through: bool) {
    // SAFETY: plain reads and writes of one of this process's own windows'
    // styles; a window that is gone makes both do nothing.
    unsafe {
        let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let bit = WS_EX_TRANSPARENT.0 as isize;
        let wanted = if through { style | bit } else { style & !bit };
        if wanted != style {
            SetWindowLongPtrW(h, GWL_EXSTYLE, wanted);
        }
    }
}

static RECORDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_recorded(yes: bool) {
    RECORDED.store(yes, Ordering::SeqCst);
}

/// Where Buddy's own windows show in a picture of the screen: nowhere,
/// unless the person wants them on recordings.
pub fn on_pictures() -> Vec<buddy_core::Rect> {
    if !RECORDED.load(Ordering::SeqCst) {
        return Vec::new();
    }
    OURS.iter()
        .map(|s| s.load(Ordering::SeqCst))
        .filter(|h| *h != 0)
        .map(|h| crate::display::window_info(Handle(h)))
        .filter(|w| w.visible)
        .map(|w| w.rect)
        .collect()
}

/// Buddy is about to use the mouse: its bar takes no click until the person
/// moves their mouse onto it again.
pub fn step_aside() {
    ASIDE.fetch_add(1, Ordering::SeqCst);
    for slot in &OURS {
        let h = slot.load(Ordering::SeqCst);
        if h != 0 {
            let_through(HWND(h as *mut _), true);
        }
    }
}

/// Counts [`step_aside`] calls, so the bar notices one.
pub(crate) fn asides() -> u64 {
    ASIDE.load(Ordering::SeqCst)
}
