//! macOS: a listen-only Quartz event tap on its own run loop thread.
//!
//! Only the virtual key code is read — never characters or the keyboard
//! layout — which also keeps the callback safe off the main thread.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use core_foundation::base::TCFType;
use core_foundation::mach_port::CFMachPortRef;
use core_foundation::runloop::{CFRunLoop, kCFRunLoopCommonModes, kCFRunLoopDefaultMode};
use core_graphics::event::{
    CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventType, CallbackResult,
    EventField,
};
use keymesh_variation::KeyEvent;

use crate::{CaptureError, Source, macos_key, pointer_key};

unsafe extern "C" {
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGEventTapIsEnabled(tap: CFMachPortRef) -> bool;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

pub fn request_permission() {
    unsafe {
        CGRequestListenEventAccess();
    }
}

pub struct Tap {
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

type Sink = Box<dyn FnMut(Source, KeyEvent) + Send>;

impl Tap {
    pub fn start(sink: Sink) -> Result<Tap, CaptureError> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_stop = stop.clone();
        let thread = thread::Builder::new()
            .name("keymesh-capture".into())
            .spawn(move || run(sink, thread_stop, ready_tx))
            .map_err(|e| CaptureError::Other(e.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Tap { stop, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => Err(CaptureError::Other("capture thread exited".into())),
        }
    }
}

/// `Some(true)` for a button going down, `Some(false)` up, `None` otherwise.
fn mouse_down(etype: CGEventType) -> Option<bool> {
    match etype {
        CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown => Some(true),
        CGEventType::LeftMouseUp | CGEventType::RightMouseUp | CGEventType::OtherMouseUp => Some(false),
        _ => None,
    }
}

/// Clicks from a trackpad carry the touch subtype (`NSEventSubtypeTouch`, 3);
/// anything else is taken for a mouse.
fn pointer_source(subtype: i64) -> Source {
    if subtype == 3 { Source::Trackpad } else { Source::Mouse }
}

/// Whether the modifier with this key code is down, from the event's flags:
/// the device-dependent bits tell left from right. `None` for keys whose flag
/// doesn't follow the key (Caps Lock) or that aren't modifiers.
fn modifier_down(code: u16, flags: u64) -> Option<bool> {
    let mask: u64 = match code {
        0x38 => 0x0000_0002, // left shift
        0x3C => 0x0000_0004, // right shift
        0x3B => 0x0000_0001, // left control
        0x3E => 0x0000_2000, // right control
        0x3A => 0x0000_0020, // left option
        0x3D => 0x0000_0040, // right option
        0x37 => 0x0000_0008, // left command
        0x36 => 0x0000_0010, // right command
        0x3F => 0x0080_0000, // fn
        _ => return None,
    };
    Some(flags & mask != 0)
}

fn run(sink: Sink, stop: Arc<AtomicBool>, ready: mpsc::Sender<Result<(), CaptureError>>) {
    let origin = Instant::now();
    let state = Mutex::new((sink, HashSet::<u16>::new()));

    let tap = CGEventTap::new(
        CGEventTapLocation::Session,
        CGEventTapPlacement::TailAppendEventTap,
        CGEventTapOptions::ListenOnly,
        vec![
            CGEventType::KeyDown,
            CGEventType::KeyUp,
            CGEventType::FlagsChanged,
            CGEventType::LeftMouseDown,
            CGEventType::LeftMouseUp,
            CGEventType::RightMouseDown,
            CGEventType::RightMouseUp,
            CGEventType::OtherMouseDown,
            CGEventType::OtherMouseUp,
        ],
        move |_proxy, etype, event| {
            let at = origin.elapsed();
            if let Some(down) = mouse_down(etype) {
                let button = event.get_integer_value_field(EventField::MOUSE_EVENT_BUTTON_NUMBER) as u32;
                let subtype = event.get_integer_value_field(EventField::MOUSE_EVENT_SUB_TYPE);
                let source = pointer_source(subtype);
                let pressure = event.get_double_value_field(EventField::MOUSE_EVENT_PRESSURE);
                log::debug!(
                    "capture: mouse button {button} {}, subtype {subtype}, pressure {pressure:.2} → {source:?}",
                    if down { "down" } else { "up" }
                );
                let key = pointer_key(button, source);
                if let Ok(mut guard) = state.lock() {
                    let (sink, _) = &mut *guard;
                    sink(source, if down { KeyEvent::Pressed { key, at } } else { KeyEvent::Released { key, at } });
                }
                return CallbackResult::Keep;
            }
            let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
            let repeat = event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
            let flags = event.get_flags().bits();
            if matches!(etype, CGEventType::FlagsChanged) {
                let source = event.get_integer_value_field(EventField::EVENT_SOURCE_STATE_ID);
                log::debug!("capture: flags changed, key {code:#x}, flags {flags:#x}, source {source}");
            }
            let Ok(mut guard) = state.lock() else { return CallbackResult::Keep };
            let (sink, held) = &mut *guard;
            let key = macos_key(code);
            let pressed = match etype {
                CGEventType::KeyDown if !repeat && held.insert(code) => Some(true),
                CGEventType::KeyUp if held.remove(&code) => Some(false),
                // Modifiers only report "flags changed". The flags say whether
                // this very key is down, so a missed or repeated event (app
                // switchers post their own) can't flip press and release.
                CGEventType::FlagsChanged => match modifier_down(code, flags) {
                    Some(true) => held.insert(code).then_some(true),
                    Some(false) => held.remove(&code).then_some(false),
                    // Caps Lock's flag is the lock, not the key: toggle.
                    None => Some(if held.remove(&code) { false } else { held.insert(code) }),
                },
                _ => None,
            };
            match pressed {
                Some(true) => sink(Source::Keyboard, KeyEvent::Pressed { key, at }),
                Some(false) => sink(Source::Keyboard, KeyEvent::Released { key, at }),
                None => {}
            }
            CallbackResult::Keep
        },
    );

    let tap = match tap {
        Ok(tap) => tap,
        Err(()) => {
            let err = if has_permission() {
                CaptureError::Other("could not create the event tap".into())
            } else {
                CaptureError::PermissionDenied
            };
            let _ = ready.send(Err(err));
            return;
        }
    };
    let Ok(source) = tap.mach_port().create_runloop_source(0) else {
        let _ = ready.send(Err(CaptureError::Other("could not create a run loop source".into())));
        return;
    };
    CFRunLoop::get_current().add_source(&source, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    let _ = ready.send(Ok(()));

    let port = tap.mach_port().as_concrete_TypeRef();
    while !stop.load(Ordering::Relaxed) {
        CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, Duration::from_millis(250), false);
        // The system disables taps that it considers slow; turn it back on.
        if !unsafe { CGEventTapIsEnabled(port) } {
            log::debug!("capture: event tap was disabled, re-enabling");
            unsafe { CGEventTapEnable(port, true) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::modifier_down;

    // Flags as macOS reports them: the generic bit plus the device bit.
    const LEFT_OPTION_DOWN: u64 = 0x0008_0000 | 0x20 | 0x100;
    const BOTH_OPTIONS_DOWN: u64 = 0x0008_0000 | 0x20 | 0x40 | 0x100;
    const NONE_DOWN: u64 = 0x100;

    #[test]
    fn option_press_and_release_follow_the_flags() {
        assert_eq!(modifier_down(0x3A, LEFT_OPTION_DOWN), Some(true));
        assert_eq!(modifier_down(0x3A, NONE_DOWN), Some(false));
    }

    #[test]
    fn left_and_right_are_told_apart() {
        // Right option goes up while the left one stays down.
        assert_eq!(modifier_down(0x3D, LEFT_OPTION_DOWN), Some(false));
        assert_eq!(modifier_down(0x3A, LEFT_OPTION_DOWN), Some(true));
        assert_eq!(modifier_down(0x3D, BOTH_OPTIONS_DOWN), Some(true));
    }

    #[test]
    fn mouse_buttons_go_down_and_up() {
        use core_graphics::event::CGEventType;
        assert_eq!(super::mouse_down(CGEventType::LeftMouseDown), Some(true));
        assert_eq!(super::mouse_down(CGEventType::OtherMouseUp), Some(false));
        assert_eq!(super::mouse_down(CGEventType::KeyDown), None);
        assert_eq!(super::pointer_source(3), crate::Source::Trackpad);
        assert_eq!(super::pointer_source(0), crate::Source::Mouse);
    }

    #[test]
    fn caps_lock_and_letters_have_no_held_flag() {
        assert_eq!(modifier_down(0x39, 0x0001_0000), None);
        assert_eq!(modifier_down(0x00, LEFT_OPTION_DOWN), None);
    }
}
