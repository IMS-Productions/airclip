use crate::{session::IssuedCode, ui};
use std::time::Instant;
use wxdragon::{clipboard::Clipboard, datetime::DateTime, prelude::*, timer::Timer};

const ID_COPY: Id = ID_HIGHEST + 3;
const CODE_WIDTH: i32 = 520;
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const EXPIRED: &str = "This code has expired. Close this window and generate a new one.";

fn clock_time_after(seconds: u64) -> String {
	let now = DateTime::now();
	let part = |value: i16| u64::try_from(value).unwrap_or_default();
	let then = (part(now.hour()) * 3600 + part(now.minute()) * 60 + part(now.second()) + seconds)
		% SECONDS_PER_DAY;
	format!("{:02}:{:02}:{:02}", then / 3600, then / 60 % 60, then % 60)
}

pub fn show(parent: &dyn WxWidget, issued: &IssuedCode) {
	let dialog = Dialog::builder(parent, "One-time code").build();
	let layout = BoxSizer::builder(Orientation::Vertical).build();
	ui::add(
		&layout,
		&StaticText::builder(&dialog)
			.with_label("One-time &code:")
			.build(),
	);
	let code = TextCtrl::builder(&dialog)
		.with_value(&issued.code)
		.with_style(TextCtrlStyle::ReadOnly)
		.with_size(ui::width(&dialog, CODE_WIDTH))
		.build();
	ui::add(&layout, &code);
	// wxMSW leaves read-only text out of Tab order unless asked.
	code.enable_focus_from_keyboard();

	let remaining = issued.expires_at.saturating_duration_since(Instant::now());
	// A fixed clock time instead of a countdown: nothing changes until the code expires.
	let expiry = StaticText::builder(&dialog)
		.with_label(&format!(
			"Expires at {}, {} seconds after it was issued. It can be used once.",
			clock_time_after(remaining.as_secs()),
			issued.lifetime_seconds
		))
		.with_size(ui::width(&dialog, CODE_WIDTH))
		.build();
	ui::add(&layout, &expiry);
	let status = StaticText::builder(&dialog)
		.with_label(ui::BLANK)
		.with_size(ui::width(&dialog, CODE_WIDTH))
		.build();
	ui::add(&layout, &status);

	let announcer = ui::announcer(&dialog);

	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	let copy = Button::builder(&dialog)
		.with_id(ID_COPY)
		.with_label("C&opy code")
		.build();
	let close = Button::builder(&dialog)
		.with_id(ID_CANCEL)
		.with_label("Close")
		.build();
	ui::add(&buttons, &copy);
	ui::add(&buttons, &close);
	layout.add_sizer(&buttons, 0, SizerFlag::AlignRight, 0);
	dialog.set_sizer_and_fit(layout, true);
	dialog.set_escape_id(ID_CANCEL);
	copy.set_default();
	dialog.centre();

	let value = issued.code.clone();
	copy.on_click(move |_| {
		let message = if Clipboard::get().set_text(&value) {
			"Code copied."
		} else {
			"Could not copy. Select the code and press Control+C."
		};
		status.set_label(message);
		live_region::announce(announcer, message);
	});

	let timer = Timer::new(&dialog);
	timer.on_tick(move |_| {
		expiry.set_label(EXPIRED);
		status.set_label(ui::BLANK);
		if copy.has_focus() {
			close.set_focus();
		}
		copy.enable(false);
		close.set_default();
		live_region::announce(announcer, EXPIRED);
	});
	timer.start(
		i32::try_from(remaining.as_millis())
			.unwrap_or(i32::MAX)
			.max(1),
		true,
	);

	code.set_focus();
	code.select_all();
	dialog.show_modal();
	timer.stop();
	drop(timer);
	dialog.destroy();
}
