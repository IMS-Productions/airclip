use objc2_app_kit::NSApplication;
use objc2_foundation::MainThreadMarker;
use wx_utils::tray::Visibility;
use wxdragon::prelude::*;

fn application() -> Option<objc2::rc::Retained<NSApplication>> {
	MainThreadMarker::new().map(NSApplication::sharedApplication)
}

pub fn hide(_visibility: &Visibility, _frame: Frame) {
	if let Some(application) = application() {
		application.hide(None);
	}
}

pub fn show(visibility: &Visibility) {
	if let Some(application) = application() {
		application.unhide(None);
		// The replacement, `activate`, needs macOS 14.
		#[allow(deprecated)]
		application.activateIgnoringOtherApps(true);
	}
	visibility.come_forward();
}

pub fn is_hidden(_frame: Frame) -> bool {
	application().is_some_and(|application| application.isHidden())
}
