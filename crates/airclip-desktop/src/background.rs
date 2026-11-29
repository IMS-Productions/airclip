//! Putting the app out of the way and bringing it back.

#[cfg(not(target_os = "macos"))]
use wx_utils::tray::Visibility;
#[cfg(not(target_os = "macos"))]
use wxdragon::prelude::*;

#[cfg(not(target_os = "macos"))]
pub fn hide(visibility: &Visibility, _frame: Frame) {
	visibility.hide();
}

#[cfg(not(target_os = "macos"))]
pub fn show(visibility: &Visibility) {
	visibility.come_forward();
}

#[cfg(not(target_os = "macos"))]
pub fn is_hidden(frame: Frame) -> bool {
	!frame.is_shown() || frame.is_iconized()
}

// macOS hides the application rather than the window, so that the Dock icon and Command+Tab
// bring it back, and any open dialog goes and returns with it.
#[cfg(target_os = "macos")]
pub use macos::{hide, is_hidden, show};

#[cfg(target_os = "macos")]
#[path = "background/macos.rs"]
mod macos;
