//! The pointer, borrowed from the person for one gesture at a time.
//!
//! A `Lease` is one gesture: it checks the window is in front, saves where
//! the person left the cursor, then runs steps (moves, glides, buttons,
//! waits, wheel, modifier keys). Rules no caller can skip:
//! - before every step: if the person touched the mouse or keyboard since the
//!   lease began, stop at once and leave the cursor where they put it;
//! - every button or key pressed is released on any exit (end, error, panic);
//! - a button goes down only where the spot shows a window the gesture is
//!   allowed to touch, never something that covers it;
//! - the cursor is put back at the end, unless the person moved it;
//! - the person's "swap mouse buttons" setting is respected.

use crate::halt::Mark;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use buddy_core::Point;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEEVENTF_XDOWN,
    MOUSEEVENTF_XUP, MOUSEINPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetSystemMetrics, SM_CXDRAG, SM_CXVIRTUALSCREEN, SM_CYDRAG,
    SM_CYVIRTUALSCREEN, SM_SWAPBUTTON, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetCursorPos,
    WindowFromPoint,
};

use crate::display::Handle;
use crate::input::{InputError, key_event, send, send_watched};
use crate::presence;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Button {
    Left,
    Right,
    Middle,
    /// Browser and Explorer "back" (X1).
    Back,
    /// "Forward" (X2).
    Forward,
}

/// How fast the pointer travels, in percent; 0: it doesn't travel, it is
/// borrowed for a gesture and put back.
static SPEED: AtomicU32 = AtomicU32::new(0);

/// Sets how Buddy moves the pointer, for the whole process: `Some(percent)`
/// travels to where it works as a hand does, and stays there; None jumps,
/// and puts it back.
pub fn set_travel(percent: Option<u32>) {
    SPEED.store(percent.map_or(0, |p| p.clamp(10, 1000)), Ordering::SeqCst);
}

/// Whether the pointer travels ([`set_travel`]).
pub fn travels() -> bool {
    travel_speed().is_some()
}

fn travel_speed() -> Option<u32> {
    Some(SPEED.load(Ordering::SeqCst)).filter(|s| *s > 0)
}

/// What the pointer just did, for whoever shows it on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Buddy works here now.
    At(Point),
    /// A button went down here.
    Pressed(Point),
}

type Watcher = Box<dyn Fn(Seen) + Send + Sync>;
static WATCHER: OnceLock<Watcher> = OnceLock::new();

/// Tells `f` what the pointer does (once per process; `f` must return at
/// once).
pub fn on_seen(f: impl Fn(Seen) + Send + Sync + 'static) {
    let _ = WATCHER.set(Box::new(f));
}

fn tell(s: Seen) {
    if let Some(w) = WATCHER.get() {
        w(s);
    }
}

/// How far apart the points of a travel are in time.
const TICK: Duration = Duration::from_millis(8);

/// The points of a hand's movement from `from` to `to`, one per `TICK`: a
/// slight curve, slow at both ends, longer for longer ways (Fitts' law with
/// a target about 40 pixels wide), ending exactly on `to`.
fn travel_path(from: Point, to: Point, percent: u32) -> Vec<Point> {
    let (dx, dy) = (f64::from(to.x - from.x), f64::from(to.y - from.y));
    let far = dx.hypot(dy);
    if far < 2.0 {
        return vec![to];
    }
    let ms = (80.0 + 95.0 * (far / 40.0 + 1.0).log2()) * 100.0 / f64::from(percent.max(1));
    let n = (ms / TICK.as_millis() as f64).ceil().clamp(2.0, 400.0) as u32;
    // To the side by a little of the way: which side depends on where it is
    // going, so the same way always looks the same.
    let side = if (from.x ^ to.y) & 1 == 0 { 1.0 } else { -1.0 };
    let bow = side * (far * 0.07).min(60.0);
    let (nx, ny) = (-dy / far, dx / far);
    (1..=n)
        .map(|i| {
            if i == n {
                return to;
            }
            let t = f64::from(i) / f64::from(n);
            // Minimum jerk: how an arm speeds up and slows down.
            let s = t * t * t * (10.0 + t * (6.0 * t - 15.0));
            let off = bow * 4.0 * s * (1.0 - s);
            Point {
                x: from.x + (dx * s + nx * off).round() as i32,
                y: from.y + (dy * s + ny * off).round() as i32,
            }
        })
        .collect()
}

/// Moves the pointer to `to` as a hand does, pressing nothing: where Buddy
/// is about to work. Does nothing when the pointer doesn't travel. Ends at
/// once when the person takes the mouse, or at a stop.
pub fn travel(to: Point, halt: Mark) -> Result<(), InputError> {
    let Some(speed) = travel_speed() else {
        return Ok(());
    };
    let desk = Desk::now();
    if !desk.contains(to) {
        return Ok(());
    }
    crate::overlay::step_aside();
    let started = presence::now();
    let path = travel_path(cursor(), to, speed);
    let last = path.len() - 1;
    for (i, p) in path.into_iter().enumerate() {
        if halt.stopped() {
            return Err(InputError::Stopped);
        }
        if presence::active_since(started) {
            return Err(InputError::TookOver);
        }
        if desk.contains(p) {
            let ev = mouse(
                MOUSEEVENTF_MOVE | MOUSEEVENTF_MOVE_NOCOALESCE,
                0,
                Some(desk.norm(p)),
            );
            if i == 0 || i == last {
                send_watched(&[ev])?;
            } else {
                send(&[ev])?;
            }
        }
        if i < last {
            std::thread::sleep(TICK);
        }
    }
    tell(Seen::At(to));
    Ok(())
}

/// One step of a gesture.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Jump to a point.
    Move(Point),
    /// Move to a point in `steps` even moves, `every` apart, as a hand does
    /// (drags need movement past the drag threshold; hover menus need a path).
    Glide {
        to: Point,
        steps: u32,
        every: Duration,
    },
    Down(Button),
    Up(Button),
    Wait(Duration),
    /// Wheel turns in Windows units (120 = one notch); positive is up / right.
    Wheel {
        vertical: i32,
        horizontal: i32,
    },
    /// A modifier or other key held during the gesture (virtual-key code).
    KeyDown(u16),
    KeyUp(u16),
}

/// Windows' double-click time and the distance a drag must move before an
/// app treats it as a drag.
pub fn double_click_time() -> Duration {
    // SAFETY: plain query.
    Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
}

pub fn drag_threshold() -> (i32, i32) {
    // SAFETY: plain queries.
    unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) }
}

/// Whether the spot `at` shows one of `allowed`, or a popup one of them
/// opened (a context menu, a drop-down, a submenu: measured on Explorer and
/// Brave, those are top-level windows owned by the app window). Nothing
/// else: not the taskbar, not another app, not a window on top.
pub fn shows(allowed: &[Handle], at: Point) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GW_OWNER, GetWindow};
    let mut w = window_at(at);
    for _ in 0..8 {
        if allowed.contains(&w) {
            return true;
        }
        // SAFETY: plain query.
        match unsafe { GetWindow(windows::Win32::Foundation::HWND(w.0 as *mut _), GW_OWNER) } {
            Ok(owner) if !owner.is_invalid() => w = Handle(owner.0 as isize),
            _ => return false,
        }
    }
    false
}

/// The top-level window that shows at `at`.
pub fn window_at(at: Point) -> Handle {
    // SAFETY: plain queries.
    let h = unsafe { GetAncestor(WindowFromPoint(POINT { x: at.x, y: at.y }), GA_ROOT) };
    Handle(h.0 as isize)
}

/// Where the pointer is.
pub fn position() -> Point {
    cursor()
}

fn cursor() -> Point {
    let mut p = POINT::default();
    // SAFETY: plain query.
    let _ = unsafe { GetCursorPos(&mut p) };
    Point { x: p.x, y: p.y }
}

/// The flags and data that press or release `b`, after the person's
/// swapped-buttons setting (Windows applies it to injected input too).
fn button_flags(b: Button, up: bool, swapped: bool) -> (MOUSE_EVENT_FLAGS, i32) {
    let b = match (b, swapped) {
        (Button::Left, true) => Button::Right,
        (Button::Right, true) => Button::Left,
        (b, _) => b,
    };
    match (b, up) {
        (Button::Left, false) => (MOUSEEVENTF_LEFTDOWN, 0),
        (Button::Left, true) => (MOUSEEVENTF_LEFTUP, 0),
        (Button::Right, false) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (Button::Right, true) => (MOUSEEVENTF_RIGHTUP, 0),
        (Button::Middle, false) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (Button::Middle, true) => (MOUSEEVENTF_MIDDLEUP, 0),
        (Button::Back, false) => (MOUSEEVENTF_XDOWN, 1),
        (Button::Back, true) => (MOUSEEVENTF_XUP, 1),
        (Button::Forward, false) => (MOUSEEVENTF_XDOWN, 2),
        (Button::Forward, true) => (MOUSEEVENTF_XUP, 2),
    }
}

/// The virtual desktop, for absolute coordinates.
#[derive(Debug, Clone, Copy)]
struct Desk {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Desk {
    fn now() -> Self {
        // SAFETY: plain queries.
        unsafe {
            Self {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                w: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
                h: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
            }
        }
    }

    /// Absolute coordinates run 0..=65535 across the whole virtual desktop.
    /// Windows' exact mapping back to pixels is not documented; rounding up
    /// lands on the exact pixel whether it truncates or rounds (the test
    /// checks both, and the real-system test reads the cursor back).
    fn norm(self, p: Point) -> (i32, i32) {
        let f =
            |v: i32, o: i32, s: i32| (((v - o) as i64 * 65536 + s as i64 - 1) / s as i64) as i32;
        (f(p.x, self.x, self.w), f(p.y, self.y, self.h))
    }

    fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32, at: Option<(i32, i32)>) -> INPUT {
    let (dx, dy, abs) = match at {
        Some((x, y)) => (x, y, MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
        None => (0, 0, MOUSE_EVENT_FLAGS(0)),
    };
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags | abs,
                time: 0,
                dwExtraInfo: crate::presence::BUDDY_INPUT,
            },
        },
    }
}

/// The pointer, borrowed for one gesture. See the module notes.
#[derive(Debug)]
pub struct Lease {
    allowed: Vec<Handle>,
    saved: Point,
    started: u64,
    /// The action this gesture belongs to: a stop since then ends it.
    halt: Mark,
    desk: Desk,
    swapped: bool,
    pos: Point,
    buttons: Vec<Button>,
    keys: Vec<u16>,
    /// A button is down and the pointer moved since: a drag is under way.
    dragging: bool,
    done: bool,
}

impl Lease {
    /// Begins a gesture in `window` (which must be in front). `also` lists
    /// other windows it may press in (the target of a drag between windows).
    pub fn begin(window: Handle, also: &[Handle], halt: Mark) -> Result<Self, InputError> {
        // SAFETY: plain query.
        let front = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
        if front.0 as isize != window.0 {
            return Err(InputError::NotInFront);
        }
        crate::overlay::step_aside();
        let saved = cursor();
        let mut allowed = vec![window];
        allowed.extend_from_slice(also);
        Ok(Self {
            allowed,
            saved,
            started: presence::now(),
            halt,
            desk: Desk::now(),
            // SAFETY: plain query.
            swapped: unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0,
            pos: saved,
            buttons: Vec::new(),
            keys: Vec::new(),
            dragging: false,
            done: false,
        })
    }

    /// The window the gesture works in.
    pub fn window(&self) -> Handle {
        self.allowed[0]
    }

    /// Also lets buttons go down in `also` (the far end of a drag).
    pub fn allow(&mut self, also: &[Handle]) {
        for &w in also {
            if !self.allowed.contains(&w) {
                self.allowed.push(w);
            }
        }
    }

    /// Whether the person used the mouse or keyboard since the lease began.
    pub fn person_moved(&self) -> bool {
        presence::active_since(self.started)
    }

    /// A parked lease serving the next action: a stop is judged from that
    /// action's start (the person still from the lease's).
    pub fn rearm(&mut self, halt: Mark) {
        self.halt = halt;
    }

    /// Why the gesture must end now, if it must: a stop, or the person.
    fn check(&self) -> Result<(), InputError> {
        if self.halt.stopped() {
            Err(InputError::Stopped)
        } else if self.person_moved() {
            Err(InputError::TookOver)
        } else {
            Ok(())
        }
    }

    /// Runs `steps`; stops at the first problem (the lease stays valid, so
    /// `end` or drop still releases everything).
    pub fn run(&mut self, steps: &[Step]) -> Result<(), InputError> {
        for step in steps {
            self.check()?;
            self.step(step)?;
        }
        self.check()
    }

    fn step(&mut self, step: &Step) -> Result<(), InputError> {
        match *step {
            Step::Move(to) => {
                if let Some(speed) = travel_speed() {
                    let path = travel_path(self.pos, to, speed);
                    let last = path.len() - 1;
                    for (i, p) in path.into_iter().enumerate() {
                        // A curve may pass over a corner no monitor covers.
                        if i == last || self.desk.contains(p) {
                            self.move_to(p, MOUSEEVENTF_MOVE_NOCOALESCE, i == 0 || i == last)?;
                        }
                        if i < last {
                            self.check()?;
                            std::thread::sleep(TICK);
                        }
                    }
                    tell(Seen::At(to));
                    return Ok(());
                }
                self.move_to(to, MOUSE_EVENT_FLAGS(0), true)
            }
            Step::Glide { to, steps, every } => {
                let from = self.pos;
                let n = steps.max(1);
                for i in 1..=n {
                    let p = Point {
                        x: from.x + (to.x - from.x) * i as i32 / n as i32,
                        y: from.y + (to.y - from.y) * i as i32 / n as i32,
                    };
                    // Only the first and last moves wait for the hooks: in
                    // between, the person check above each step suffices.
                    self.move_to(p, MOUSEEVENTF_MOVE_NOCOALESCE, i == 1 || i == n)?;
                    if i < n {
                        self.check()?;
                        std::thread::sleep(every);
                    }
                }
                Ok(())
            }
            Step::Down(b) => {
                if !shows(&self.allowed, self.pos) {
                    return Err(InputError::Covered);
                }
                let (f, d) = button_flags(b, false, self.swapped);
                send_watched(&[mouse(f, d, None)])?;
                self.buttons.push(b);
                tell(Seen::Pressed(self.pos));
                Ok(())
            }
            Step::Up(b) => {
                // A drag must not drop into a window it was not meant for
                // (one that came up on top meanwhile): Escape cancels the
                // drag, then the button comes up.
                let moved = self.buttons.contains(&b) && !shows(&self.allowed, self.pos);
                if moved {
                    let _ = send(&[key_event(0x1B, false), key_event(0x1B, true)]);
                }
                let (f, d) = button_flags(b, true, self.swapped);
                send_watched(&[mouse(f, d, None)])?;
                self.buttons.retain(|&x| x != b);
                self.dragging &= !self.buttons.is_empty();
                if moved {
                    Err(InputError::Covered)
                } else {
                    Ok(())
                }
            }
            Step::Wait(d) => {
                // Wait in small slices so the person is noticed quickly.
                let until = std::time::Instant::now() + d;
                while std::time::Instant::now() < until {
                    self.check()?;
                    std::thread::sleep(Duration::from_millis(5).min(d));
                }
                Ok(())
            }
            Step::Wheel {
                vertical,
                horizontal,
            } => {
                // The wheel goes to the window under the cursor.
                if !shows(&self.allowed, self.pos) {
                    return Err(InputError::Covered);
                }
                let mut events = Vec::new();
                if vertical != 0 {
                    events.push(mouse(MOUSEEVENTF_WHEEL, vertical, None));
                }
                if horizontal != 0 {
                    events.push(mouse(MOUSEEVENTF_HWHEEL, horizontal, None));
                }
                send_watched(&events)
            }
            Step::KeyDown(vk) => {
                send_watched(&[key_event(vk, false)])?;
                self.keys.push(vk);
                Ok(())
            }
            Step::KeyUp(vk) => {
                send_watched(&[key_event(vk, true)])?;
                self.keys.retain(|&k| k != vk);
                Ok(())
            }
        }
    }

    fn move_to(
        &mut self,
        to: Point,
        extra: MOUSE_EVENT_FLAGS,
        watched: bool,
    ) -> Result<(), InputError> {
        if !self.desk.contains(to) {
            return Err(InputError::OffScreen);
        }
        let ev = mouse(MOUSEEVENTF_MOVE | extra, 0, Some(self.desk.norm(to)));
        if watched {
            send_watched(&[ev])?;
        } else {
            send(&[ev])?;
        }
        self.dragging |= !self.buttons.is_empty() && to != self.pos;
        self.pos = to;
        Ok(())
    }

    /// Releases everything held and puts the cursor back, unless the person
    /// moved it: then it is theirs and `TookOver` is returned.
    pub fn end(mut self) -> Result<(), InputError> {
        self.finish()
    }

    fn finish(&mut self) -> Result<(), InputError> {
        if self.done {
            return Ok(());
        }
        self.done = true;
        let mut ups: Vec<INPUT> = Vec::new();
        // Stopped mid-drag: letting go here would drop whatever is dragged
        // wherever the pointer happens to be. Escape cancels the drag first
        // (a file drag, a window move, a selection rectangle).
        if self.dragging {
            ups.push(key_event(0x1B, false));
            ups.push(key_event(0x1B, true));
        }
        for b in self.buttons.drain(..).rev() {
            let (f, d) = button_flags(b, true, self.swapped);
            ups.push(mouse(f, d, None));
        }
        for vk in self.keys.drain(..).rev() {
            ups.push(key_event(vk, true));
        }
        let released = send(&ups);
        if self.person_moved() {
            return Err(InputError::TookOver);
        }
        // A pointer that travels stays where it worked, as a hand does.
        if travel_speed().is_some() {
            return released;
        }
        // SAFETY: puts the cursor back where the person left it.
        let _ = unsafe { SetCursorPos(self.saved.x, self.saved.y) };
        released
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// Runs a whole gesture in one lease.
pub fn gesture(
    window: Handle,
    also: &[Handle],
    steps: &[Step],
    halt: Mark,
) -> Result<(), InputError> {
    let mut lease = Lease::begin(window, also, halt)?;
    let ran = lease.run(steps);
    let ended = lease.end();
    ran.and(ended)
}

/// Steps for `count` clicks of `button` at `at` with `keys` held.
pub fn click_steps(at: Point, button: Button, count: u32, keys: &[u16]) -> Vec<Step> {
    let mut s = vec![Step::Move(at)];
    s.extend(keys.iter().map(|&k| Step::KeyDown(k)));
    for _ in 0..count.max(1) {
        s.push(Step::Down(button));
        s.push(Step::Up(button));
    }
    s.extend(keys.iter().rev().map(|&k| Step::KeyUp(k)));
    s
}

/// Steps for a drag from `from` to `to`: press, move past the drag
/// threshold, glide to the target, dwell there, release.
pub fn drag_steps(
    from: Point,
    to: Point,
    button: Button,
    keys: &[u16],
    dwell: Duration,
) -> Vec<Step> {
    let (tx, ty) = drag_threshold();
    let nudge = Point {
        x: from.x + if to.x >= from.x { tx * 2 } else { -tx * 2 },
        y: from.y + if to.y >= from.y { ty * 2 } else { -ty * 2 },
    };
    let distance = ((to.x - from.x).pow(2) + (to.y - from.y).pow(2)) as f64;
    let steps = (distance.sqrt() / 12.0).ceil().clamp(6.0, 60.0) as u32;
    let mut s = vec![Step::Move(from)];
    s.extend(keys.iter().map(|&k| Step::KeyDown(k)));
    s.extend([
        Step::Down(button),
        Step::Wait(Duration::from_millis(60)),
        Step::Glide {
            to: nudge,
            steps: 3,
            every: Duration::from_millis(15),
        },
        Step::Glide {
            to,
            steps,
            every: Duration::from_millis(10),
        },
        Step::Wait(dwell),
        Step::Up(button),
    ]);
    s.extend(keys.iter().rev().map(|&k| Step::KeyUp(k)));
    s
}

/// Steps for hovering along `path` (cascading menus), resting `rest` on
/// each point.
pub fn hover_steps(path: &[Point], rest: Duration) -> Vec<Step> {
    let mut s = Vec::new();
    for (i, &p) in path.iter().enumerate() {
        if i == 0 {
            s.push(Step::Move(p));
        } else {
            s.push(Step::Glide {
                to: p,
                steps: 8,
                every: Duration::from_millis(12),
            });
        }
        s.push(Step::Wait(rest));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swapped_buttons_swap_left_and_right_only() {
        assert_eq!(
            button_flags(Button::Left, false, false).0,
            MOUSEEVENTF_LEFTDOWN
        );
        assert_eq!(
            button_flags(Button::Left, false, true).0,
            MOUSEEVENTF_RIGHTDOWN
        );
        assert_eq!(
            button_flags(Button::Right, true, true).0,
            MOUSEEVENTF_LEFTUP
        );
        assert_eq!(
            button_flags(Button::Middle, false, true).0,
            MOUSEEVENTF_MIDDLEDOWN
        );
        assert_eq!(
            button_flags(Button::Back, false, true),
            (MOUSEEVENTF_XDOWN, 1)
        );
        assert_eq!(
            button_flags(Button::Forward, true, false),
            (MOUSEEVENTF_XUP, 2)
        );
    }

    #[test]
    fn absolute_coordinates_land_on_the_exact_pixel() {
        // Windows maps back with x * width / 65536 (rounded down).
        for desk in [
            Desk {
                x: 0,
                y: 0,
                w: 1366,
                h: 768,
            },
            Desk {
                x: -1920,
                y: -300,
                w: 3840,
                h: 1380,
            },
        ] {
            for p in [
                Point {
                    x: desk.x,
                    y: desk.y,
                },
                Point {
                    x: desk.x + 1,
                    y: desk.y + 7,
                },
                Point {
                    x: desk.x + desk.w / 2,
                    y: desk.y + desk.h / 3,
                },
                Point {
                    x: desk.x + desk.w - 1,
                    y: desk.y + desk.h - 1,
                },
            ] {
                let (nx, ny) = desk.norm(p);
                assert!((0..=65535).contains(&nx) && (0..=65535).contains(&ny));
                let truncated = |n: i32, o: i32, s: i32| o + (n as i64 * s as i64 / 65536) as i32;
                let rounded =
                    |n: i32, o: i32, s: i32| o + ((n as i64 * s as i64 + 32768) / 65536) as i32;
                for back in [truncated, rounded] {
                    assert_eq!(back(nx, desk.x, desk.w), p.x, "{p:?} on {desk:?}");
                    assert_eq!(back(ny, desk.y, desk.h), p.y, "{p:?} on {desk:?}");
                }
            }
        }
    }

    #[test]
    fn a_drag_presses_moves_past_the_threshold_dwells_and_releases() {
        let s = drag_steps(
            Point { x: 10, y: 10 },
            Point { x: 300, y: 10 },
            Button::Left,
            &[0x11],
            Duration::from_millis(200),
        );
        assert_eq!(s.first(), Some(&Step::Move(Point { x: 10, y: 10 })));
        let down = s
            .iter()
            .position(|x| *x == Step::Down(Button::Left))
            .unwrap();
        let up = s.iter().position(|x| *x == Step::Up(Button::Left)).unwrap();
        assert!(s.iter().position(|x| *x == Step::KeyDown(0x11)).unwrap() < down);
        assert!(s.iter().position(|x| *x == Step::KeyUp(0x11)).unwrap() > up);
        assert!(matches!(s[up - 1], Step::Wait(d) if d == Duration::from_millis(200)));
        assert!(matches!(s[up - 2], Step::Glide { to, .. } if to == Point { x: 300, y: 10 }));
    }

    #[test]
    fn clicks_repeat_with_keys_held_around_them() {
        let s = click_steps(Point { x: 5, y: 5 }, Button::Left, 3, &[0x10]);
        assert_eq!(
            s.iter().filter(|x| **x == Step::Down(Button::Left)).count(),
            3
        );
        assert_eq!(s[1], Step::KeyDown(0x10));
        assert_eq!(s.last(), Some(&Step::KeyUp(0x10)));
    }
}
