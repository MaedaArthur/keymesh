//! Global key listening. Emits presses and real releases, never auto-repeat,
//! and never anything about what was typed beyond which physical key moved.

use keymesh_variation::KeyEvent;

mod layout;
#[cfg(target_os = "macos")]
mod macos;

pub use layout::macos_key;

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
            CaptureError::PermissionDenied => write!(f, "keyboard monitoring permission not granted"),
            CaptureError::Unsupported => write!(f, "key capture is not supported on this platform yet"),
            CaptureError::Other(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// Listening stops when this is dropped.
pub struct Capture {
    #[cfg(target_os = "macos")]
    _inner: macos::Tap,
}

/// Starts listening; `on_event` runs on the capture thread.
pub fn start(on_event: impl FnMut(KeyEvent) + Send + 'static) -> Result<Capture, CaptureError> {
    #[cfg(target_os = "macos")]
    {
        macos::Tap::start(Box::new(on_event)).map(|inner| Capture { _inner: inner })
    }
    #[cfg(not(target_os = "macos"))]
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
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Asks the OS for keyboard monitoring (shows the system prompt once).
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
