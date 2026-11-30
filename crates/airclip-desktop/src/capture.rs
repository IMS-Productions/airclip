//! Which clipboard changes go into history. Nothing here touches the UI.

use airclip_protocol::MAX_TEXT_BYTES;

/// What the clipboard holds, as far as history is concerned.
#[derive(Clone)]
// Not every platform's clipboard code can report every variant.
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Content {
	Text(String),
	/// Not text, or marked as private by the program that put it there.
	Skip,
	/// Another program has the clipboard open.
	Busy,
}

pub trait Source {
	/// Moves forward on every clipboard change. `None` where capture is not supported.
	fn revision(&self) -> Option<u64>;
	fn content(&self) -> Content;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Observed {
	Nothing,
	/// Offered again on every poll until `accept`ed.
	Copy {
		text: String,
		revision: u64,
	},
	TooLarge,
}

pub struct Capture {
	seen: Option<u64>,
	paused: bool,
	ignored: Vec<String>,
}

impl Capture {
	/// `current` is the revision at startup: what was copied before then stays out.
	pub fn new(current: Option<u64>, paused: bool) -> Self {
		Self {
			seen: current,
			paused,
			ignored: Vec::new(),
		}
	}

	pub fn paused(&self) -> bool {
		self.paused
	}

	pub fn set_paused(&mut self, paused: bool) {
		self.paused = paused;
	}

	/// Keeps a secret airclip itself showed, such as a pairing code or a locked entry, out of
	/// history.
	pub fn ignore(&mut self, text: &str) {
		let text = text.trim();
		if !self.ignored.iter().any(|ignored| ignored == text) {
			self.ignored.push(text.into());
		}
	}

	pub fn accept(&mut self, revision: u64) {
		self.seen = Some(revision);
	}

	pub fn poll(&mut self, source: &impl Source) -> Observed {
		let Some(revision) = source.revision() else {
			return Observed::Nothing;
		};
		if self.seen == Some(revision) {
			return Observed::Nothing;
		}
		// Paused changes are marked seen, so resuming does not pick them up.
		if self.paused {
			self.accept(revision);
			return Observed::Nothing;
		}
		let text = match source.content() {
			Content::Busy => return Observed::Nothing,
			Content::Skip => None,
			Content::Text(text) => Some(text),
		};
		// A change during the read may not be the content that was checked for privacy.
		if source.revision() != Some(revision) {
			return Observed::Nothing;
		}
		let wanted = text.filter(|text| {
			!text.is_empty() && !self.ignored.iter().any(|ignored| ignored == text.trim())
		});
		match wanted {
			Some(text) if text.len() <= MAX_TEXT_BYTES => Observed::Copy { text, revision },
			oversized => {
				self.accept(revision);
				if oversized.is_some() {
					Observed::TooLarge
				} else {
					Observed::Nothing
				}
			}
		}
	}
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
