use crate::capture::Content;
use wxdragon::prelude::*;

/// There is no private mark to add here.
pub fn set_private(_owner: &Frame, text: &str) -> bool {
	super::set(text)
}

pub const SUPPORTED: bool = false;

pub fn revision() -> Option<u64> {
	None
}

pub fn content() -> Content {
	Content::Skip
}
