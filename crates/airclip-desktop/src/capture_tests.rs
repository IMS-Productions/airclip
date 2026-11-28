use super::*;
use std::cell::Cell;

struct Fake {
	revision: Cell<u64>,
	content: Content,
	/// Another program copies while this one is being read.
	changes_during_read: bool,
}

impl Fake {
	fn text(revision: u64, text: &str) -> Self {
		Self::new(revision, Content::Text(text.into()))
	}

	fn new(revision: u64, content: Content) -> Self {
		Self {
			revision: Cell::new(revision),
			content,
			changes_during_read: false,
		}
	}
}

impl Source for Fake {
	fn revision(&self) -> Option<u64> {
		Some(self.revision.get())
	}

	fn content(&self) -> Content {
		if self.changes_during_read {
			self.revision.set(self.revision.get() + 1);
		}
		self.content.clone()
	}
}

fn copy(text: &str, revision: u64) -> Observed {
	Observed::Copy {
		text: text.into(),
		revision,
	}
}

#[test]
fn what_was_already_on_the_clipboard_is_not_captured() {
	let mut capture = Capture::new(Some(5), false);
	assert_eq!(capture.poll(&Fake::text(5, "old")), Observed::Nothing);
}

#[test]
fn a_copy_is_offered_until_it_is_accepted() {
	let mut capture = Capture::new(Some(5), false);
	let clipboard = Fake::text(6, "new");
	assert_eq!(capture.poll(&clipboard), copy("new", 6));
	assert_eq!(capture.poll(&clipboard), copy("new", 6));
	capture.accept(6);
	assert_eq!(capture.poll(&clipboard), Observed::Nothing);
}

#[test]
fn copies_made_while_paused_stay_out_after_resuming() {
	let mut capture = Capture::new(Some(5), true);
	let clipboard = Fake::text(6, "secret");
	assert_eq!(capture.poll(&clipboard), Observed::Nothing);
	capture.set_paused(false);
	assert_eq!(capture.poll(&clipboard), Observed::Nothing);
	assert_eq!(capture.poll(&Fake::text(7, "after")), copy("after", 7));
}

#[test]
fn private_and_empty_content_is_never_offered() {
	let mut capture = Capture::new(Some(5), false);
	assert_eq!(
		capture.poll(&Fake::new(6, Content::Skip)),
		Observed::Nothing
	);
	assert_eq!(capture.poll(&Fake::text(6, "later")), Observed::Nothing);
	assert_eq!(capture.poll(&Fake::text(7, "")), Observed::Nothing);
}

#[test]
fn a_busy_clipboard_is_read_again() {
	let mut capture = Capture::new(Some(5), false);
	assert_eq!(
		capture.poll(&Fake::new(6, Content::Busy)),
		Observed::Nothing
	);
	assert_eq!(capture.poll(&Fake::text(6, "free")), copy("free", 6));
}

#[test]
fn text_replaced_while_being_read_is_not_offered() {
	let mut capture = Capture::new(Some(5), false);
	let mut clipboard = Fake::text(6, "which one?");
	clipboard.changes_during_read = true;
	assert_eq!(capture.poll(&clipboard), Observed::Nothing);
}

#[test]
fn an_ignored_text_is_never_offered() {
	let mut capture = Capture::new(Some(5), false);
	capture.ignore("123456".into());
	assert_eq!(capture.poll(&Fake::text(6, "123456")), Observed::Nothing);
	assert_eq!(capture.poll(&Fake::text(7, " 123456\n")), Observed::Nothing);
	assert_eq!(capture.poll(&Fake::text(8, "other")), copy("other", 8));
}

#[test]
fn text_too_large_to_sync_is_reported_once() {
	let mut capture = Capture::new(Some(5), false);
	let clipboard = Fake::text(6, &"x".repeat(MAX_TEXT_BYTES + 1));
	assert_eq!(capture.poll(&clipboard), Observed::TooLarge);
	assert_eq!(capture.poll(&clipboard), Observed::Nothing);
}
