use crate::capture::Content;

pub const SUPPORTED: bool = false;

pub fn revision() -> Option<u64> {
	None
}

pub fn content() -> Content {
	Content::Skip
}
