use crate::capture::Content;
use windows_sys::{
	Win32::System::{
		DataExchange::{
			CloseClipboard, GetClipboardData, GetClipboardSequenceNumber,
			IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
		},
		Memory::{GlobalLock, GlobalSize, GlobalUnlock},
	},
	w,
};
use wxdragon::prelude::Clipboard;

pub const SUPPORTED: bool = true;
const CF_UNICODETEXT: u32 = 13;

pub fn revision() -> Option<u64> {
	// SAFETY: takes nothing and only reads a counter. Zero means no clipboard access.
	let number = unsafe { GetClipboardSequenceNumber() };
	(number != 0).then_some(u64::from(number))
}

pub fn content() -> Content {
	if !available(CF_UNICODETEXT) {
		return Content::Skip;
	}
	match private() {
		None => Content::Busy,
		Some(true) => Content::Skip,
		// wxDragon returns an empty string when the second half of its read fails.
		Some(false) => Clipboard::get()
			.get_text()
			.filter(|text| !text.is_empty())
			.map_or(Content::Busy, Content::Text),
	}
}

fn register(name: *const u16) -> u32 {
	// SAFETY: callers pass NUL-terminated literals.
	unsafe { RegisterClipboardFormatW(name) }
}

fn available(format: u32) -> bool {
	// SAFETY: takes a format number and only reads.
	unsafe { IsClipboardFormatAvailable(format) != 0 }
}

/// `None` if the marks could not be read.
fn private() -> Option<bool> {
	// The presence of either of these is the whole mark.
	let excluded = [
		w!("ExcludeClipboardContentFromMonitorProcessing"),
		w!("Clipboard Viewer Ignore"),
	];
	if excluded.into_iter().any(|name| available(register(name))) {
		return Some(true);
	}
	// These carry a number, and zero means no.
	let permissions = [
		w!("CanIncludeInClipboardHistory"),
		w!("CanUploadToCloudClipboard"),
	];
	for name in permissions {
		let format = register(name);
		if available(format) && read_number(format)? == 0 {
			return Some(true);
		}
	}
	Some(false)
}

fn read_number(format: u32) -> Option<u32> {
	// SAFETY: the clipboard is closed again on every path. The data stays owned by the
	// clipboard, and is read only while locked and only if it is large enough.
	unsafe {
		if OpenClipboard(std::ptr::null_mut()) == 0 {
			return None;
		}
		let handle = GetClipboardData(format);
		let mut number = None;
		if !handle.is_null() && GlobalSize(handle) >= size_of::<u32>() {
			let data = GlobalLock(handle).cast::<u32>();
			if !data.is_null() {
				number = Some(data.read_unaligned());
				GlobalUnlock(handle);
			}
		}
		CloseClipboard();
		number
	}
}
