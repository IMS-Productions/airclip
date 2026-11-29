//! The dialogs opened for one history entry.

use crate::{
	form::{self, Field, Form, Job, Outcome},
	session, ui,
};
use airclip_core::Core;
use airclip_protocol::acceptable_name;
use uuid::Uuid;
use wxdragon::prelude::*;

const CONTENTS_WIDTH: i32 = 520;
const CONTENTS_HEIGHT: i32 = 320;

/// Shows an entry's full text in a read-only box.
pub fn show_contents(parent: &dyn WxWidget, text: &str) {
	let dialog = Dialog::builder(parent, "Entry contents").build();
	let layout = BoxSizer::builder(Orientation::Vertical).build();
	ui::add(
		&layout,
		&StaticText::builder(&dialog)
			.with_label("&Contents:")
			.build(),
	);
	let contents = TextCtrl::builder(&dialog)
		.with_value(text)
		.with_style(TextCtrlStyle::ReadOnly | TextCtrlStyle::MultiLine)
		.with_size(dialog.from_dip(Size::new(CONTENTS_WIDTH, CONTENTS_HEIGHT)))
		.build();
	layout.add(&contents, 1, SizerFlag::All | SizerFlag::Expand, 6);
	contents.enable_focus_from_keyboard();
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label("Close")
		.build();
	layout.add(&close, 0, SizerFlag::All | SizerFlag::AlignRight, 6);
	dialog.set_sizer_and_fit(layout, true);
	dialog.set_escape_id(ID_CANCEL);
	dialog.centre();
	contents.set_focus();
	contents.set_insertion_point(0);
	dialog.show_modal();
	dialog.destroy();
}

/// Returns the plaintext of a locked entry, or `None` if the user cancelled.
pub fn ask_password(parent: &dyn WxWidget, core: &Core, id: Uuid) -> Option<String> {
	let form = Form {
		title: "Locked entry",
		intro: "Enter this entry's password. The entry stays locked.",
		fields: vec![Field::password("&Password:")],
		submit: "&Unlock",
		alternate: None,
		cancel: "Cancel",
		working: "Unlocking…",
	};
	let core = core.clone();
	let outcome = form::show(parent, form, move |values| {
		let (core, password) = (core.clone(), values[0].clone());
		Ok(Box::new(move || core.unlock_text(id, &password)) as Job<_>)
	});
	match outcome {
		Outcome::Submitted(text) => Some(text),
		_ => None,
	}
}

/// Returns true if the entry was locked.
pub fn lock(parent: &dyn WxWidget, core: &Core, id: Uuid) -> bool {
	let form = Form {
		title: "Lock entry",
		intro: "The text is encrypted with this password on every device and on the server. A forgotten password cannot be recovered.",
		fields: vec![
			Field::password("&Password:"),
			Field::password("&Confirm password:"),
		],
		submit: "&Lock",
		alternate: None,
		cancel: "Cancel",
		working: "Locking…",
	};
	let core = core.clone();
	let outcome = form::show(parent, form, move |values| {
		session::check_new_password(&values[0], &values[1])?;
		let (core, password) = (core.clone(), values[0].clone());
		Ok(Box::new(move || core.lock_entry(id, &password)) as Job<_>)
	});
	matches!(outcome, Outcome::Submitted(()))
}

/// Returns the new name, empty if it was removed, or `None` if the user cancelled.
pub fn rename(parent: &dyn WxWidget, core: &Core, id: Uuid, name: &str) -> Option<String> {
	let form = Form {
		title: "Rename entry",
		intro: "Leave the name empty to remove it. Names are not encrypted, even on locked entries.",
		fields: vec![Field::text("&Name:", name)],
		submit: "&Rename",
		alternate: None,
		cancel: "Cancel",
		working: "Saving…",
	};
	let core = core.clone();
	let outcome = form::show(parent, form, move |values| {
		let name = values[0].trim().to_owned();
		if !acceptable_name(&name) {
			return Err((0, "Use a shorter name.".into()));
		}
		let core = core.clone();
		Ok(Box::new(move || core.rename(id, &name).map(|()| name)) as Job<_>)
	});
	match outcome {
		Outcome::Submitted(name) => Some(name),
		_ => None,
	}
}
