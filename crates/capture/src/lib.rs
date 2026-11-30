//! Global key and click listening. Emits presses and real releases, never
//! auto-repeat, and never anything about what was typed beyond which physical
//! key (or mouse button) moved.

use keymesh_variation::KeyEvent;

mod layout;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

pub use layout::{linux_key, macos_key, windows_key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// The OS hasn't granted keyboard monitoring to this process.
    PermissionDenied,
    Unsupported,
    Other(String),
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CaptureError::PermissionDenied => write!(f, "{}", permission_help()),
            CaptureError::Unsupported => write!(f, "key capture is not supported on this platform yet"),
            CaptureError::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Where an input came from. Mouse buttons arrive as keys with their own ids
/// (see [`pointer_key`]), so the same variation model can shape clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Keyboard,
    Mouse,
    Trackpad,
}

/// Key ids for mouse buttons start here, clear of every keyboard code.
pub const POINTER_KEY_BASE: u32 = 0x1000;

/// A mouse button as a key: left is 0, right 1, the rest up from there. A
/// mouse usually sits right of the keyboard, a trackpad in the middle.
pub fn pointer_key(button: u32, source: Source) -> keymesh_variation::Key {
    let x = if source == Source::Mouse { 60 } else { 0 };
    keymesh_variation::Key::new(POINTER_KEY_BASE + button, keymesh_variation::KeyClass::Generic).at(x)
}

/// Listening stops when this is dropped.
pub struct Capture {
    #[cfg(target_os = "macos")]
    _inner: macos::Tap,
    #[cfg(target_os = "linux")]
    _inner: linux::Tap,
    #[cfg(target_os = "windows")]
    _inner: windows::Tap,
}

/// Starts listening; `on_event` runs on the capture thread.
pub fn start(on_event: impl FnMut(Source, KeyEvent) + Send + 'static) -> Result<Capture, CaptureError> {
    #[cfg(target_os = "macos")]
    {
        macos::Tap::start(Box::new(on_event)).map(|inner| Capture { _inner: inner })
    }
    #[cfg(target_os = "linux")]
    {
        linux::Tap::start(Box::new(on_event)).map(|inner| Capture { _inner: inner })
    }
    #[cfg(target_os = "windows")]
    {
        windows::Tap::start(Box::new(on_event)).map(|inner| Capture { _inner: inner })
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = on_event;
        Err(CaptureError::Unsupported)
    }
}

/// Whether keyboard monitoring is currently allowed, without prompting.
pub fn has_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::has_permission()
    }
    #[cfg(target_os = "linux")]
    {
        linux::has_permission()
    }
    #[cfg(target_os = "windows")]
    {
        windows::has_permission()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        false
    }
}

/// What the user has to do to let keymesh hear the keyboard, in a sentence.
pub fn permission_help() -> &'static str {
    if cfg!(target_os = "linux") {
        "keymesh needs to read /dev/input: run `sudo usermod -aG input $USER`, then log out and back in"
    } else {
        "keyboard monitoring permission not granted"
    }
}

/// Asks the OS for keyboard monitoring (shows the system prompt once; on
/// Linux there is no prompt, see [`permission_help`]).
pub fn request_permission() {
    #[cfg(target_os = "macos")]
    macos::request_permission();
}

/// Where the user grants the permission by hand.
pub fn permission_settings_url() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some("x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent")
    } else {
        None
    }
}
