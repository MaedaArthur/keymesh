//! Linux: reads input devices straight from the kernel (`/dev/input/event*`),
//! which works under Wayland and X11 alike. No compositor lets an app listen
//! to the keyboard globally, so this is the one way that works everywhere;
//! it needs read access to the devices, i.e. being in the `input` group.
//!
//! One reader thread per device, plus a scanner that picks up devices
//! plugged in later. Only key codes are read, never what they type.

use std::collections::HashSet;
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use evdev::{Device, EventType, KeyCode};
use keymesh_variation::KeyEvent;

use crate::{CaptureError, Source, linux_key, pointer_key};

/// How long a reader waits for input before checking whether to stop.
const POLL: Duration = Duration::from_millis(250);
/// How often to look for newly plugged devices.
const RESCAN: Duration = Duration::from_secs(2);

type Sink = Box<dyn FnMut(Source, KeyEvent) + Send>;

/// What a device is to us, from what it reports it can do.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Keyboard,
    Pointer(Source),
}

fn kind_of(device: &Device) -> Option<Kind> {
    let keys = device.supported_keys()?;
    if keys.contains(KeyCode::KEY_A) && keys.contains(KeyCode::KEY_SPACE) {
        return Some(Kind::Keyboard);
    }
    if keys.contains(KeyCode::BTN_LEFT) {
        // Touchpads report finger tools; mice don't.
        let touchpad = keys.contains(KeyCode::BTN_TOOL_FINGER);
        return Some(Kind::Pointer(if touchpad { Source::Trackpad } else { Source::Mouse }));
    }
    None
}

/// Mouse buttons as keymesh button numbers: left 0, right 1, middle 2, then
/// side and extra.
fn button_of(code: u16) -> Option<u32> {
    match code {
        0x110..=0x114 => Some((code - 0x110) as u32),
        _ => None,
    }
}

pub fn has_permission() -> bool {
    evdev::enumerate().any(|(_, d)| kind_of(&d) == Some(Kind::Keyboard))
}

pub struct Tap {
    stop: Arc<AtomicBool>,
    threads: Arc<Mutex<Vec<thread::JoinHandle<()>>>>,
    scanner: Option<thread::JoinHandle<()>>,
}

impl Drop for Tap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.scanner.take() {
            let _ = t.join();
        }
        if let Ok(mut threads) = self.threads.lock() {
            for t in threads.drain(..) {
                let _ = t.join();
            }
        }
    }
}

impl Tap {
    pub fn start(sink: Sink) -> Result<Tap, CaptureError> {
        if !has_permission() {
            return Err(CaptureError::PermissionDenied);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let sink = Arc::new(Mutex::new(sink));
        let threads: Arc<Mutex<Vec<thread::JoinHandle<()>>>> = Arc::default();
        let watched: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let origin = Instant::now();

        let scan = {
            let (stop, sink, threads, watched) = (stop.clone(), sink.clone(), threads.clone(), watched.clone());
            move || {
                for (path, device) in evdev::enumerate() {
                    let Some(kind) = kind_of(&device) else { continue };
                    let Ok(mut seen) = watched.lock() else { return };
                    if !seen.insert(path.clone()) {
                        continue;
                    }
                    drop(seen);
                    log::info!("capture: {kind:?} {}", device.name().unwrap_or("?"));
                    let (stop, sink, watched) = (stop.clone(), sink.clone(), watched.clone());
                    let handle = thread::Builder::new()
                        .name("keymesh-capture".into())
                        .spawn(move || {
                            read(device, kind, origin, &stop, &sink);
                            if let Ok(mut seen) = watched.lock() {
                                seen.remove(&path);
                            }
                        });
                    if let (Ok(handle), Ok(mut threads)) = (handle, threads.lock()) {
                        threads.push(handle);
                    }
                }
            }
        };
        scan();
        let scanner_stop = stop.clone();
        let scanner = thread::Builder::new()
            .name("keymesh-capture-scan".into())
            .spawn(move || {
                let mut last = Instant::now();
                while !scanner_stop.load(Ordering::Relaxed) {
                    thread::sleep(POLL);
                    if last.elapsed() >= RESCAN {
                        scan();
                        last = Instant::now();
                    }
                }
            })
            .map_err(|e| CaptureError::Other(e.to_string()))?;
        Ok(Tap { stop, threads, scanner: Some(scanner) })
    }
}

/// Reads one device until it goes away or we stop.
fn read(mut device: Device, kind: Kind, origin: Instant, stop: &AtomicBool, sink: &Mutex<Sink>) {
    let _ = device.set_nonblocking(true);
    let fd = device.as_raw_fd();
    while !stop.load(Ordering::Relaxed) {
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd for an fd the device keeps open.
        let ready = unsafe { libc::poll(&mut pfd, 1, POLL.as_millis() as libc::c_int) };
        if ready < 0 || pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
            log::info!("capture: device gone");
            return;
        }
        if ready == 0 {
            continue;
        }
        let events = match device.fetch_events() {
            Ok(events) => events,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(e) => {
                log::info!("capture: device gone ({e})");
                return;
            }
        };
        for event in events {
            // 0 = up, 1 = down, 2 = auto-repeat (never a new stroke).
            if event.event_type() != EventType::KEY || event.value() == 2 {
                continue;
            }
            let down = event.value() == 1;
            let at = origin.elapsed();
            let (source, key) = match kind {
                Kind::Keyboard => (Source::Keyboard, linux_key(event.code())),
                Kind::Pointer(source) => {
                    let Some(button) = button_of(event.code()) else { continue };
                    (source, pointer_key(button, source))
                }
            };
            if let Ok(mut sink) = sink.lock() {
                sink(source, if down { KeyEvent::Pressed { key, at } } else { KeyEvent::Released { key, at } });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::button_of;

    #[test]
    fn mouse_buttons_number_from_left() {
        assert_eq!(button_of(0x110), Some(0)); // BTN_LEFT
        assert_eq!(button_of(0x111), Some(1)); // BTN_RIGHT
        assert_eq!(button_of(0x112), Some(2)); // BTN_MIDDLE
        // A touchpad's touch and finger codes aren't buttons.
        assert_eq!(button_of(0x14a), None); // BTN_TOUCH
        assert_eq!(button_of(0x145), None); // BTN_TOOL_FINGER
    }
}
