//! The parts of the system clipboard wxWidgets does not offer: change counting, and the marks
//! password managers use to keep a copy out of clipboard histories.

use crate::capture::{Content, Source};

#[cfg(target_os = "macos")]
#[path = "clipboard/macos.rs"]
mod platform;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "clipboard/unsupported.rs"]
mod platform;
#[cfg(windows)]
#[path = "clipboard/windows.rs"]
mod platform;

pub use platform::{SUPPORTED, revision, set_private};
use wxdragon::clipboard::Clipboard;

/// Writes text and keeps it available after AirClip closes.
pub fn set(text: &str) -> bool {
	let clipboard = Clipboard::get();
	let stored = clipboard.set_text(text);
	if stored {
		clipboard.flush();
	}
	stored
}

pub struct SystemClipboard;

impl Source for SystemClipboard {
	fn revision(&self) -> Option<u64> {
		revision()
	}

	fn content(&self) -> Content {
		platform::content()
	}
}
