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
use keymesh_variation::{Key, KeyClass, KeyEvent};

use crate::CaptureError;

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

type Sink = Box<dyn FnMut(KeyEvent) + Send>;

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

fn run(sink: Sink, stop: Arc<AtomicBool>, ready: mpsc::Sender<Result<(), CaptureError>>) {
    let origin = Instant::now();
    let state = Mutex::new((sink, HashSet::<u16>::new()));

    let tap = CGEventTap::new(
        CGEventTapLocation::Session,
        CGEventTapPlacement::TailAppendEventTap,
        CGEventTapOptions::ListenOnly,
        vec![CGEventType::KeyDown, CGEventType::KeyUp, CGEventType::FlagsChanged],
        move |_proxy, etype, event| {
            let at = origin.elapsed();
            let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE) as u16;
            let repeat = event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT) != 0;
            let Ok(mut guard) = state.lock() else { return CallbackResult::Keep };
            let (sink, held) = &mut *guard;
            let key = key_for(code);
            let pressed = match etype {
                CGEventType::KeyDown if !repeat && held.insert(code) => Some(true),
                CGEventType::KeyUp if held.remove(&code) => Some(false),
                // Modifiers only report "flags changed": toggle on what we hold.
                CGEventType::FlagsChanged => Some(if held.remove(&code) { false } else { held.insert(code) }),
                _ => None,
            };
            match pressed {
                Some(true) => sink(KeyEvent::Pressed { key, at }),
                Some(false) => sink(KeyEvent::Released { key, at }),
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

/// macOS virtual key codes (Carbon `kVK_*`).
fn key_for(code: u16) -> Key {
    let class = match code {
        49 => KeyClass::Space,
        36 | 76 => KeyClass::Enter,
        51 => KeyClass::Backspace,
        54..=63 => KeyClass::Modifier,
        _ => KeyClass::Generic,
    };
    Key { id: code as u32, class }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_special_keys() {
        assert_eq!(key_for(49).class, KeyClass::Space);
        assert_eq!(key_for(36).class, KeyClass::Enter);
        assert_eq!(key_for(76).class, KeyClass::Enter);
        assert_eq!(key_for(51).class, KeyClass::Backspace);
        assert_eq!(key_for(56).class, KeyClass::Modifier); // shift
        assert_eq!(key_for(55).class, KeyClass::Modifier); // command
        assert_eq!(key_for(0).class, KeyClass::Generic); // a
        assert_eq!(key_for(53).class, KeyClass::Generic); // escape
    }
}
