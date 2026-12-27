//! The window behind Buddy's bar: on top of everything at the top of the
//! main monitor, see-through where nothing is drawn, and out of the way of
//! every click until the person's own mouse is on it. Also the icon beside
//! the clock and the halo that shows where Buddy's pointer works.
//!
//! What is drawn and what a click means is the [`View`]'s; this owns the
//! windows, the mouse and the keyboard.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, CreateBitmap, DeleteObject, HGDIOBJ,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::Input::Ime::{
    CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_LBUTTON,
    VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetCurrentInputMessageSource, IMO_HARDWARE, IMO_SYSTEM, INPUT_MESSAGE_SOURCE,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GWL_STYLE, GetCursorPos,
    GetForegroundWindow, GetMessageExtraInfo, GetWindowLongPtrW, HICON, HWND_TOPMOST, ICONINFO,
    IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_SIZEWE, IDOK, IsZoomed, LoadCursorW, MA_NOACTIVATE,
    MB_ICONINFORMATION, MB_OK, MB_OKCANCEL, MF_SEPARATOR, MF_STRING, MSG, MWMO_INPUTAVAILABLE,
    MessageBoxW, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, QS_ALLINPUT,
    RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetCursor, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
    TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLOSE,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEWHEEL, WM_RBUTTONUP,
    WM_SETCURSOR, WNDCLASSW, WS_CAPTION, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use crate::canvas::{Area, Canvas, CanvasError};
use crate::display::Handle;
use crate::overlay;
use crate::presence;

/// A key or a character typed into the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Typed {
    Char(char),
    /// A key that isn't a character, by its virtual-key code.
    Key {
        vk: u16,
        ctrl: bool,
        shift: bool,
    },
}

/// What the person picked from the icon beside the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Open,
    Settings,
    ShowOrHide,
    Quit,
}

/// What happened since the last picture. Places are in logical pixels, from
/// the top left of the picture.
#[derive(Debug, Clone, Default)]
pub struct Input {
    /// Where the person's pointer is, while it is on the bar or a button
    /// pressed on it is still down.
    pub mouse: Option<(f32, f32)>,
    pub pressed: bool,
    pub down: bool,
    pub released: bool,
    /// The last press or key came from a real mouse, finger or keyboard:
    /// no program made it, Buddy included.
    pub genuine: bool,
    /// Wheel notches, away from the person being positive.
    pub wheel: f32,
    pub typed: Vec<Typed>,
    /// The bar has the keyboard.
    pub focused: bool,
    pub pick: Option<Pick>,
    /// The window in front fills the whole screen (a film, a game).
    pub fullscreen: bool,
    /// Buddy, not the person, moved the pointer last.
    pub buddys_pointer: bool,
    /// The width of the monitor.
    pub screen: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    Text,
    Sideways,
}

/// How the picture just drawn is to be shown.
#[derive(Debug, Clone)]
pub struct Output {
    /// The part of the picture in use, around its middle and from its top.
    pub size: (f32, f32),
    pub opacity: f32,
    /// Where the middle of the bar is across the monitor, 0 to 1.
    pub at: f32,
    /// Where the person's mouse counts as being on the bar.
    pub hot: Vec<Area>,
    /// The person is typing in it.
    pub keyboard: bool,
    pub cursor: Cursor,
    /// Where the text caret is, for languages composed in a small window.
    pub caret: Option<(f32, f32)>,
    /// Draw again within this time, whatever happens.
    pub next: Duration,
    /// Shows on screenshots and recordings.
    pub recorded: bool,
    /// Draw the halo around the pointer this strongly (0: none).
    pub halo: f32,
}

/// What a panel shows and does.
pub trait View {
    /// The picture's size, at most, in logical pixels.
    fn extent(&self) -> (f32, f32);
    /// Takes what happened, draws the picture, and says how to show it.
    fn frame(&mut self, input: &Input, canvas: &mut Canvas) -> Output;
    /// Draws the halo in the middle of a square `side` wide.
    fn halo(&mut self, canvas: &mut Canvas, side: f32);
    /// Draws the icon beside the clock in a square `side` wide.
    fn icon(&mut self, canvas: &mut Canvas, side: f32);
    /// What pointing at that icon says.
    fn tip(&self) -> String;
}

/// Asks a running panel for another picture, or to end, from any thread.
#[derive(Debug, Clone, Default)]
pub struct Waker {
    window: Arc<AtomicIsize>,
    over: Arc<AtomicBool>,
}

impl Waker {
    pub fn wake(&self) {
        let h = self.window.load(Ordering::SeqCst);
        if h != 0 {
            // SAFETY: posts a message to our own window; one that is gone
            // makes it fail harmlessly.
            let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), WAKE, WPARAM(0), LPARAM(0)) };
        }
    }
    /// Ends the panel.
    pub fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
        self.wake();
    }
}

/// Opens the bar of the Buddy that is already running, if it has one.
pub fn open_running() -> bool {
    // SAFETY: finds a window by its class and posts it a message of ours.
    unsafe {
        FindWindowW(CLASS, None)
            .and_then(|h| PostMessageW(Some(h), WAKE, WPARAM(1), LPARAM(0)))
            .is_ok()
    }
}

/// Says something in a plain window with an OK button (before there is a
/// bar to say it on), and waits for it.
pub fn tell(text: &str) {
    let text = HSTRING::from(text);
    // SAFETY: the strings outlive the call.
    unsafe { MessageBoxW(None, &text, w!("Buddy"), MB_OK | MB_ICONINFORMATION) };
}

/// The same, with a choice: whether the person chose OK.
pub fn confirm(text: &str) -> bool {
    let text = HSTRING::from(text);
    // SAFETY: the strings outlive the call.
    unsafe { MessageBoxW(None, &text, w!("Buddy"), MB_OKCANCEL | MB_ICONINFORMATION) == IDOK }
}

const WAKE: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const HALO_SIDE: f32 = 96.0;

/// What the window procedure saw, until the next picture.
#[derive(Default)]
struct Inbox {
    input: Input,
    cursor: Cursor,
    /// The keyboard went to another window.
    left: bool,
    tray: Option<u32>,
    shell_restarted: bool,
    shell_message: u32,
}

thread_local! {
    static INBOX: RefCell<Inbox> = RefCell::new(Inbox::default());
}

#[derive(Debug, thiserror::Error)]
pub enum PanelError {
    #[error("Windows refused the bar's window: {0}")]
    Window(#[from] windows::core::Error),
    #[error(transparent)]
    Canvas(#[from] CanvasError),
    #[error("there is no monitor")]
    NoMonitor,
}

/// Whether the message being handled came from a real device; None: Buddy's
/// own hands sent it.
fn source() -> Option<bool> {
    // SAFETY: plain queries about the message this thread is handling.
    unsafe {
        if GetMessageExtraInfo().0 as usize == presence::BUDDY_INPUT {
            return None;
        }
        let mut s = INPUT_MESSAGE_SOURCE::default();
        Some(
            GetCurrentInputMessageSource(&mut s).is_ok()
                && matches!(s.originId, IMO_HARDWARE | IMO_SYSTEM),
        )
    }
}

fn held(vk: u16) -> bool {
    // SAFETY: plain query.
    (unsafe { GetKeyState(i32::from(vk)) }) < 0
}

extern "system" fn procedure(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = INBOX.with(|b| {
        // Windows may call this again from inside a call it makes.
        let mut b = b.try_borrow_mut().ok()?;
        match msg {
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_LBUTTONDOWN | WM_LBUTTONUP => {
                if let Some(genuine) = source() {
                    b.input.genuine = genuine;
                    if msg == WM_LBUTTONDOWN {
                        b.input.pressed = true;
                        b.input.down = true;
                    } else {
                        b.input.released = b.input.down;
                        b.input.down = false;
                    }
                }
            }
            WM_MOUSEWHEEL => b.input.wheel += f32::from((wp.0 >> 16) as i16) / 120.0,
            WM_CHAR => {
                // Characters outside the basic plane come in two halves;
                // the second completes the first.
                thread_local!(static HALF: RefCell<Option<u16>> = const { RefCell::new(None) });
                let unit = wp.0 as u16;
                let c = HALF.with_borrow_mut(|half| match half.take() {
                    Some(first) => char::decode_utf16([first, unit])
                        .next()
                        .and_then(|r| r.ok()),
                    None if (0xD800..0xDC00).contains(&unit) => {
                        *half = Some(unit);
                        None
                    }
                    None => char::from_u32(u32::from(unit)),
                });
                if let Some(c) = c.filter(|c| !c.is_control()) {
                    b.input.typed.push(Typed::Char(c));
                }
            }
            WM_KEYDOWN => {
                if let Some(genuine) = source() {
                    b.input.genuine = genuine;
                    b.input.typed.push(Typed::Key {
                        vk: wp.0 as u16,
                        ctrl: held(VK_CONTROL.0) && !held(VK_MENU.0),
                        shift: held(VK_SHIFT.0),
                    });
                }
                // Not consumed: it may still become a character.
                return None;
            }
            WM_ACTIVATE => {
                b.left |= wp.0 & 0xffff == 0;
                return None;
            }
            WM_SETCURSOR => {
                set_cursor(b.cursor);
                return Some(LRESULT(1));
            }
            // Alt+F4 in it closes nothing.
            WM_CLOSE => {}
            WAKE if wp.0 == 1 => b.input.pick = Some(Pick::Open),
            WAKE => {}
            TRAY => b.tray = Some(lp.0 as u32 & 0xffff),
            m if m != 0 && m == b.shell_message => b.shell_restarted = true,
            _ => return None,
        }
        Some(LRESULT(0))
    });
    // The mouse is the bar's until the button is up, wherever it goes. (Not
    // above: both calls make Windows call this procedure again.)
    // SAFETY: `h` is this thread's own window.
    unsafe {
        match msg {
            WM_LBUTTONDOWN => {
                SetCapture(h);
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
            }
            _ => {}
        }
    }
    // SAFETY: the default for every message not handled above.
    handled.unwrap_or_else(|| unsafe { DefWindowProcW(h, msg, wp, lp) })
}

fn set_cursor(c: Cursor) {
    let id: PCWSTR = match c {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::Text => IDC_IBEAM,
        Cursor::Sideways => IDC_SIZEWE,
    };
    // SAFETY: Windows' own cursors, which are never freed.
    unsafe {
        if let Ok(c) = LoadCursorW(None, id) {
            SetCursor(Some(c));
        }
    }
}

/// One see-through window on top of everything.
struct Layer {
    window: HWND,
    canvas: Canvas,
    shown: bool,
}

impl Layer {
    fn new(w: f32, h: f32, scale: f32) -> Result<Self, PanelError> {
        let canvas = Canvas::new(w, h, scale)?;
        // SAFETY: the class was registered in `run`; the strings outlive the
        // call; the window is destroyed in Drop on this same thread.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT,
                CLASS,
                w!("Buddy"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(GetModuleHandleW(None)?.into()),
                None,
            )?
        };
        overlay::register(window);
        Ok(Self {
            window,
            canvas,
            shown: false,
        })
    }

    fn recorded(&self, yes: bool) {
        // SAFETY: a setting of this thread's own window.
        if let Err(e) = unsafe {
            SetWindowDisplayAffinity(
                self.window,
                if yes {
                    WDA_NONE
                } else {
                    WDA_EXCLUDEFROMCAPTURE
                },
            )
        } {
            tracing::warn!(target: "buddy::bar", "the bar can't be kept off recordings: {e}");
        }
    }

    /// Shows the part of the picture `size` big that starts at `from`
    /// (real pixels) with its top left at `at` on the desktop.
    fn show(&mut self, at: POINT, from: POINT, size: SIZE, opacity: f32) {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (opacity.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: the source is this layer's own bitmap, selected in its own
        // device context; every pointer is to a local that outlives the call.
        unsafe {
            if let Err(e) = UpdateLayeredWindow(
                self.window,
                None,
                Some(&at),
                Some(&size),
                Some(self.canvas.dc()),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            ) {
                tracing::debug!(target: "buddy::bar", "the bar wasn't shown: {e}");
            }
            if !self.shown {
                let _ = ShowWindow(self.window, SW_SHOWNOACTIVATE);
                self.shown = true;
            }
        }
    }

    fn hide(&mut self) {
        if self.shown {
            // SAFETY: this thread's own window.
            let _ = unsafe { ShowWindow(self.window, SW_HIDE) };
            self.shown = false;
        }
    }

    /// Back above windows that put themselves on top since.
    fn raise(&self) {
        // SAFETY: this thread's own window; nothing but its place changes.
        let _ = unsafe {
            SetWindowPos(
                self.window,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        overlay::unregister(self.window);
        // SAFETY: created by this thread, destroyed once.
        let _ = unsafe { DestroyWindow(self.window) };
    }
}

const CLASS: PCWSTR = w!("BuddyBar");

/// The icon beside the clock.
struct Tray {
    window: HWND,
    icon: HICON,
}

impl Tray {
    fn new(window: HWND, view: &mut dyn View, scale: f32) -> Result<Self, PanelError> {
        let side = 16.0;
        let mut c = Canvas::new(side, side, scale)?;
        c.draw(|c| view.icon(c, side))?;
        let (w, h, bits) = c.pixels();
        let mask = vec![0u8; (w as usize).div_ceil(16) * 2 * h as usize];
        // SAFETY: both bitmaps are made from buffers of exactly their size,
        // copied into the icon, and freed here.
        let icon = unsafe {
            let color = CreateBitmap(w as i32, h as i32, 1, 32, Some(bits.as_ptr().cast()));
            let mask = CreateBitmap(w as i32, h as i32, 1, 1, Some(mask.as_ptr().cast()));
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: BOOL(1),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: mask,
                hbmColor: color,
            });
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteObject(HGDIOBJ(mask.0));
            icon?
        };
        let t = Self { window, icon };
        t.tell(true, &view.tip());
        Ok(t)
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: self.icon,
            ..Default::default()
        }
    }

    fn tell(&self, add: bool, tip: &str) {
        let mut d = self.data();
        for (to, c) in d.szTip.iter_mut().take(127).zip(tip.encode_utf16()) {
            *to = c;
        }
        // SAFETY: `d` is complete and outlives the call.
        let _ = unsafe { Shell_NotifyIconW(if add { NIM_ADD } else { NIM_MODIFY }, &d) };
    }

    /// The icon's menu; waits for the pick.
    fn menu(&self) -> Option<Pick> {
        // SAFETY: the menu is made, shown and destroyed here; its owner must
        // be in front for a click elsewhere to close it.
        unsafe {
            let m = CreatePopupMenu().ok()?;
            for (i, text) in [
                (1, w!("Open Buddy")),
                (2, w!("Settings")),
                (3, w!("Show or hide the bar")),
            ] {
                let _ = AppendMenuW(m, MF_STRING, i, text);
            }
            let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(m, MF_STRING, 4, w!("Quit Buddy"));
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let _ = SetForegroundWindow(self.window);
            let r = TrackPopupMenu(
                m,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                None,
                self.window,
                None,
            );
            let _ = DestroyMenu(m);
            match r.0 {
                1 => Some(Pick::Open),
                2 => Some(Pick::Settings),
                3 => Some(Pick::ShowOrHide),
                4 => Some(Pick::Quit),
                _ => None,
            }
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: removes the icon this value added, then frees it.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = DestroyIcon(self.icon);
        }
    }
}

fn pointer() -> POINT {
    let mut p = POINT::default();
    // SAFETY: plain query.
    let _ = unsafe { GetCursorPos(&mut p) };
    p
}

fn front() -> HWND {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }
}

/// Whether the window in front fills monitor `m` (not the desktop itself).
fn fullscreen(m: &crate::Monitor) -> bool {
    let f = front();
    if f.is_invalid() || overlay::is_ours(Handle(f.0 as isize)) {
        return false;
    }
    // A maximized window with its title bar isn't full screen, though it is
    // as big when the taskbar hides itself.
    // SAFETY: plain queries.
    let maximized = unsafe {
        IsZoomed(f).as_bool()
            && GetWindowLongPtrW(f, GWL_STYLE) as u32 & WS_CAPTION.0 == WS_CAPTION.0
    };
    if maximized {
        return false;
    }
    let i = crate::window_info(Handle(f.0 as isize));
    i.rect.x <= m.rect.x
        && i.rect.y <= m.rect.y
        && i.rect.right() >= m.rect.right()
        && i.rect.bottom() >= m.rect.bottom()
        && !matches!(i.class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd")
}

/// Runs the panel on this thread until `waker` ends it.
pub fn run(view: &mut dyn View, waker: &Waker) -> Result<(), PanelError> {
    // The person's own moves are told from Buddy's by the input hooks.
    let hooks = presence::start()
        .inspect_err(|e| tracing::warn!(target: "buddy::bar", "{e}; the bar follows any pointer"))
        .is_ok();
    // SAFETY: a class for this process's own windows, registered once (a
    // second time fails harmlessly); its procedure is `procedure` above.
    unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: GetModuleHandleW(None)?.into(),
            lpszClassName: CLASS,
            ..Default::default()
        });
    }
    let main = |all: Vec<crate::Monitor>| {
        let i = all.iter().position(|m| m.primary).unwrap_or(0);
        all.into_iter().nth(i)
    };
    let mut monitor = main(crate::monitors()).ok_or(PanelError::NoMonitor)?;
    let (w, h) = view.extent();
    let mut bar = Layer::new(w, h, monitor.scale())?;
    let mut halo = Layer::new(HALO_SIDE, HALO_SIDE, monitor.scale())?;
    let mut recorded = false;
    bar.recorded(recorded);
    halo.recorded(recorded);
    let mut tray = Tray::new(bar.window, view, monitor.scale())
        .inspect_err(|e| tracing::warn!(target: "buddy::bar", "no icon beside the clock: {e}"))
        .ok();
    INBOX.with_borrow_mut(|b| {
        // SAFETY: plain registration of Windows' own message name.
        b.shell_message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    });
    waker.window.store(bar.window.0 as isize, Ordering::SeqCst);

    let mut hot: Vec<Area> = Vec::new();
    let mut origin = POINT::default();
    let mut moves = presence::counts().0;
    let mut asides = overlay::asides();
    let mut persons = false;
    let mut last = pointer();
    let mut typing_over: Option<HWND> = None;
    let mut told = view.tip();
    let mut looked = Instant::now();
    let mut covered = false;
    while !waker.over.load(Ordering::SeqCst) {
        let mut msg = MSG::default();
        // SAFETY: the usual loop over this thread's own messages.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Now and then: the monitor, other windows on top, full screen.
        if looked.elapsed() > Duration::from_millis(700) {
            looked = Instant::now();
            if let Some(m) = main(crate::monitors()) {
                if m.scale() != monitor.scale() {
                    bar.canvas.resize(w, h, m.scale())?;
                    halo.canvas.resize(HALO_SIDE, HALO_SIDE, m.scale())?;
                }
                monitor = m;
            }
            covered = fullscreen(&monitor);
            bar.raise();
        }
        let scale = monitor.scale();

        // Whose pointer it is: Buddy's hands, or the person's mouse.
        let p = pointer();
        let (m, a) = (presence::counts().0, overlay::asides());
        if a != asides {
            persons = false;
        }
        if m != moves || (!hooks && p != last) {
            persons = true;
        } else if p != last {
            persons = false;
        }
        (moves, asides, last) = (m, a, p);
        let at = (
            (p.x - origin.x) as f32 / scale,
            (p.y - origin.y) as f32 / scale,
        );

        let mut input = INBOX.with_borrow_mut(|b| {
            let down = b.input.down;
            let mut i = std::mem::take(&mut b.input);
            // Held from one picture to the next.
            b.input.down = down;
            b.input.genuine = i.genuine;
            i.focused = !b.left && typing_over.is_some();
            if std::mem::take(&mut b.left) {
                typing_over = None;
            }
            i
        });
        // SAFETY: plain query: something is being dragged over the bar.
        let dragging =
            !input.down && !input.released && unsafe { GetAsyncKeyState(VK_LBUTTON.0.into()) } < 0;
        let on = persons && bar.shown && !dragging && hot.iter().any(|a| a.holds(at));
        overlay::let_through(bar.window, !(on || input.down));
        input.mouse = (on || input.down || input.released || input.pressed).then_some(at);
        input.buddys_pointer = !persons;
        input.fullscreen = covered;
        input.screen = monitor.rect.w as f32 / scale;
        let (clicked, restarted) =
            INBOX.with_borrow_mut(|b| (b.tray.take(), std::mem::take(&mut b.shell_restarted)));
        if let Some(t) = &tray {
            if restarted {
                t.tell(true, &told);
            }
            match clicked {
                Some(WM_LBUTTONUP) => input.pick = Some(Pick::Open),
                Some(WM_RBUTTONUP) => input.pick = t.menu(),
                _ => {}
            }
        }

        let mut out = None;
        bar.canvas.draw(|c| out = Some(view.frame(&input, c)))?;
        let out = out.expect("draw calls it once");

        if out.recorded != recorded {
            recorded = out.recorded;
            overlay::set_recorded(recorded);
            bar.recorded(recorded);
            halo.recorded(recorded);
        }
        let tip = view.tip();
        if tip != told {
            told = tip;
            if let Some(t) = &tray {
                t.tell(false, &told);
            }
        }
        INBOX.with_borrow_mut(|b| {
            if b.cursor != out.cursor {
                b.cursor = out.cursor;
                if on {
                    set_cursor(out.cursor);
                }
            }
        });

        // Where it goes: around `at` across the monitor, never off it.
        let (pw, _) = bar.canvas.size_px();
        let size = SIZE {
            cx: ((out.size.0 * scale).ceil() as i32).clamp(1, pw),
            cy: ((out.size.1 * scale).ceil() as i32).max(1),
        };
        let middle = monitor.rect.x + (monitor.rect.w as f32 * out.at) as i32;
        let left = (middle - size.cx / 2).clamp(
            monitor.rect.x,
            (monitor.rect.right() - size.cx).max(monitor.rect.x),
        );
        let from = POINT {
            x: (pw - size.cx) / 2,
            y: 0,
        };
        origin = POINT {
            x: left - from.x,
            y: monitor.rect.y,
        };
        hot = out.hot;
        if out.opacity > 0.0 {
            bar.show(
                POINT {
                    x: left,
                    y: monitor.rect.y,
                },
                from,
                size,
                out.opacity,
            );
        } else {
            bar.hide();
        }

        // The keyboard, while the person types here; back where it was after.
        if out.keyboard && typing_over.is_none() {
            let was = front();
            // SAFETY: this thread's own window, right after the person's
            // click on it: Windows lets it take the front.
            unsafe {
                if SetForegroundWindow(bar.window).as_bool() {
                    let _ = SetFocus(Some(bar.window));
                    typing_over = Some(was);
                    INBOX.with_borrow_mut(|b| b.left = false);
                }
            }
        } else if !out.keyboard
            && let Some(was) = typing_over.take()
            && front() == bar.window
            && !was.is_invalid()
        {
            // SAFETY: gives the front back; a window that is gone fails.
            let _ = unsafe { SetForegroundWindow(was) };
        }
        if let (true, Some((x, y))) = (typing_over.is_some(), out.caret) {
            compose_at(bar.window, (x - from.x as f32 / scale, y), scale);
        }

        // The halo goes with the pointer while Buddy holds it.
        if out.halo > 0.01 {
            halo.canvas.draw(|c| view.halo(c, HALO_SIDE))?;
            let (hw, hh) = halo.canvas.size_px();
            let p = pointer();
            halo.show(
                POINT {
                    x: p.x - hw / 2,
                    y: p.y - hh / 2,
                },
                POINT::default(),
                SIZE { cx: hw, cy: hh },
                out.halo,
            );
        } else {
            halo.hide();
        }

        // Watch the pointer closely only when it is near the bar.
        let near = p.y - monitor.rect.y < 240 && p.y >= monitor.rect.y;
        let next = out
            .next
            .min(Duration::from_millis(if near { 30 } else { 120 }));
        // SAFETY: waits for this thread's messages or the time.
        unsafe {
            MsgWaitForMultipleObjectsEx(
                None,
                next.as_millis().max(1) as u32,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
    waker.window.store(0, Ordering::SeqCst);
    drop(tray.take());
    Ok(())
}

/// Puts the small window some languages are composed in beside the caret.
fn compose_at(h: HWND, (x, y): (f32, f32), scale: f32) {
    // SAFETY: the context is this window's own and released right after use.
    unsafe {
        let c = ImmGetContext(h);
        if c.is_invalid() {
            return;
        }
        let _ = ImmSetCompositionWindow(
            c,
            &COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: POINT {
                    x: (x * scale) as i32,
                    y: (y * scale) as i32,
                },
                ..Default::default()
            },
        );
        let _ = ImmReleaseContext(h, c);
    }
}

const CF_UNICODETEXT: u32 = 13;

/// The text on the clipboard, if there is any.
pub fn clipboard_text() -> Option<String> {
    // SAFETY: the clipboard is closed on every path; its text is copied out
    // while it is locked, and always ends with a zero.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = (|| {
            let data = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
            let p = GlobalLock(data).cast::<u16>();
            if p.is_null() {
                return None;
            }
            let n = (0..1usize << 20).find(|&i| *p.add(i) == 0)?;
            let t = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(data);
            Some(t)
        })();
        let _ = CloseClipboard();
        text
    }
}

/// Puts `text` on the clipboard.
pub fn set_clipboard_text(text: &str) {
    let t = HSTRING::from(text);
    let bytes = (t.len() + 1) * 2;
    // SAFETY: the memory is big enough for the text and its ending zero;
    // the clipboard owns it once SetClipboardData has taken it.
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let p = GlobalLock(m).cast::<u16>();
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(t.as_ptr(), p, t.len() + 1);
                let _ = GlobalUnlock(m);
                let _ = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(m.0)));
            }
        }
        let _ = CloseClipboard();
    }
}
