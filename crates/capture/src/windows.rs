//! Windows: low-level keyboard and mouse hooks (`WH_KEYBOARD_LL`,
//! `WH_MOUSE_LL`) on their own thread with a message loop. They need no
//! permission; the one limit is that apps running as administrator don't
//! pass their input to a hook in a normal process.
//!
//! Keys are read by scan code (the physical key), never by character.
//! Input injected by software (AutoHotkey, password managers, remapping
//! tools) is skipped: nobody typed it, so it shouldn't sound.

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use keymesh_variation::KeyEvent;
use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, LLMHF_INJECTED, MSG,
    MSLLHOOKSTRUCT, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::{CaptureError, Source, pointer_key, windows_key};

/// Keys with no scan code (some media keys) get ids from here, by virtual key.
const NO_SCAN_BASE: u32 = 0x4000;
/// Right Shift reports the extended flag in low-level hooks, though it is the
/// plain 0x36 key.
const RIGHT_SHIFT: u16 = 0x36;

type Sink = Box<dyn FnMut(Source, KeyEvent) + Send>;

/// What the hook procedures need; they run on the hook thread only.
struct State {
    sink: Sink,
    held: HashSet<u32>,
    origin: Instant,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

pub fn has_permission() -> bool {
    true
}

pub struct Tap {
    thread_id: u32,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // SAFETY: posting to a thread id we got from that thread.
        unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Tap {
    pub fn start(sink: Sink) -> Result<Tap, CaptureError> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("keymesh-capture".into())
            .spawn(move || run(sink, ready_tx))
            .map_err(|e| CaptureError::Other(e.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Tap { thread_id, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(CaptureError::Other("capture thread exited".into())),
        }
    }
}

fn run(sink: Sink, ready: mpsc::Sender<Result<u32, CaptureError>>) {
    STATE.with(|s| *s.borrow_mut() = Some(State { sink, held: HashSet::new(), origin: Instant::now() }));
    // SAFETY: plain Win32 calls; the procedures are `extern "system"` fns that
    // live for the whole program, and the hooks are removed before returning.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0);
        if keyboard.is_null() {
            let _ = ready.send(Err(CaptureError::Other("could not install the keyboard hook".into())));
            return;
        }
        let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0);
        if mouse.is_null() {
            log::warn!("capture: could not install the mouse hook; clicks stay silent");
        }
        let _ = ready.send(Ok(GetCurrentThreadId()));

        // The hooks are called from inside this loop; WM_QUIT ends it.
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}

        UnhookWindowsHookEx(keyboard);
        if !mouse.is_null() {
            UnhookWindowsHookEx(mouse);
        }
    }
}

fn emit(source: Source, key: keymesh_variation::Key, down: bool) {
    STATE.with(|s| {
        let Ok(mut state) = s.try_borrow_mut() else { return };
        let Some(state) = state.as_mut() else { return };
        // Held keys repeat their key-down; only the first one is a stroke.
        let fresh = if down { state.held.insert(key.id) } else { state.held.remove(&key.id) };
        if !fresh {
            return;
        }
        let at = state.origin.elapsed();
        (state.sink)(source, if down { KeyEvent::Pressed { key, at } } else { KeyEvent::Released { key, at } });
    });
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: for WH_KEYBOARD_LL, lparam points at a KBDLLHOOKSTRUCT.
        let k = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if k.flags & LLKHF_INJECTED == 0 {
            let up = wparam as u32 == WM_KEYUP || wparam as u32 == WM_SYSKEYUP;
            let scan = k.scanCode as u16;
            let extended = k.flags & LLKHF_EXTENDED != 0 && scan != RIGHT_SHIFT;
            let key = if scan == 0 {
                keymesh_variation::Key::new(NO_SCAN_BASE + k.vkCode, keymesh_variation::KeyClass::Generic)
            } else {
                windows_key(scan, extended)
            };
            emit(Source::Keyboard, key, !up);
        }
    }
    // SAFETY: passing the event on, as every hook must.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// A button message as (button number, down): left 0, right 1, middle 2,
/// X1 3, X2 4. `None` for moves and wheels, which are most of the traffic.
fn button_of(message: u32, mouse_data: u32) -> Option<(u32, bool)> {
    Some(match message {
        WM_LBUTTONDOWN => (0, true),
        WM_LBUTTONUP => (0, false),
        WM_RBUTTONDOWN => (1, true),
        WM_RBUTTONUP => (1, false),
        WM_MBUTTONDOWN => (2, true),
        WM_MBUTTONUP => (2, false),
        WM_XBUTTONDOWN | WM_XBUTTONUP => (2 + (mouse_data >> 16), message == WM_XBUTTONDOWN),
        _ => return None,
    })
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32
        && let Some((button, down)) = {
            // SAFETY: for WH_MOUSE_LL, lparam points at an MSLLHOOKSTRUCT.
            let m = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
            if m.flags & LLMHF_INJECTED == 0 { button_of(wparam as u32, m.mouseData) } else { None }
        }
    {
        // Low-level hooks can't tell a touchpad from a mouse; both play the mouse.
        emit(Source::Mouse, pointer_key(button, Source::Mouse), down);
    }
    // SAFETY: passing the event on, as every hook must.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_messages_become_buttons() {
        assert_eq!(button_of(WM_LBUTTONDOWN, 0), Some((0, true)));
        assert_eq!(button_of(WM_RBUTTONUP, 0), Some((1, false)));
        assert_eq!(button_of(WM_XBUTTONDOWN, 2 << 16), Some((4, true)));
        assert_eq!(button_of(0x0200, 0), None); // WM_MOUSEMOVE
    }
}
