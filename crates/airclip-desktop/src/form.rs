//! A modal form that stays open while its request runs, so a failure can be retried in place.

use crate::{task::Task, ui};
use anyhow::Result;
use std::{cell::RefCell, rc::Rc};
use wxdragon::{prelude::*, timer::Timer};

const ID_SUBMIT: Id = ID_HIGHEST + 1;
const ID_ALTERNATE: Id = ID_HIGHEST + 2;
const POLL_MILLISECONDS: i32 = 100;
const FIELD_WIDTH: i32 = 360;

pub struct Field {
	pub label: &'static str,
	pub value: String,
	pub password: bool,
}

impl Field {
	pub fn text(label: &'static str, value: impl Into<String>) -> Self {
		Self {
			label,
			value: value.into(),
			password: false,
		}
	}

	pub fn password(label: &'static str) -> Self {
		Self {
			label,
			value: String::new(),
			password: true,
		}
	}
}

pub struct Form {
	pub title: &'static str,
	pub intro: &'static str,
	pub fields: Vec<Field>,
	pub submit: &'static str,
	pub alternate: Option<&'static str>,
	pub cancel: &'static str,
	pub working: &'static str,
}

pub enum Outcome<T> {
	Submitted(T),
	Alternate,
	Cancelled,
}

pub type Job<T> = Box<dyn FnOnce() -> Result<T> + Send>;

/// A rejected input: the index of the field to focus and the message to show.
pub type Invalid = (usize, String);

struct State<T> {
	task: Option<Task<T>>,
	result: Option<T>,
}

fn set_busy(fields: &[TextCtrl], status: StaticText, announcer: StaticText, message: &str) {
	// Read-only rather than disabled: disabling the focused control loses focus.
	for field in fields {
		field.set_editable(message.is_empty());
	}
	status.set_label(if message.is_empty() {
		ui::BLANK
	} else {
		message
	});
	live_region::announce(announcer, message);
}

fn focus_field(fields: &[TextCtrl], index: usize) {
	if let Some(field) = fields.get(index) {
		field.set_focus();
		field.select_all();
	}
}

/// `validate` runs on the UI thread and returns the blocking job to run for the entered values.
pub fn show<T: Send + 'static>(
	parent: &dyn WxWidget,
	form: Form,
	validate: impl Fn(&[String]) -> Result<Job<T>, Invalid> + 'static,
) -> Outcome<T> {
	let dialog = Dialog::builder(parent, form.title).build();
	let layout = BoxSizer::builder(Orientation::Vertical).build();
	if !form.intro.is_empty() {
		let intro = StaticText::builder(&dialog).with_label(form.intro).build();
		intro.wrap(dialog.from_dip_int(FIELD_WIDTH));
		ui::add(&layout, &intro);
	}
	let fields: Vec<TextCtrl> = form
		.fields
		.iter()
		.map(|field| {
			// A label created immediately before its control becomes the accessible name.
			ui::add(
				&layout,
				&StaticText::builder(&dialog).with_label(field.label).build(),
			);
			let style = if field.password {
				TextCtrlStyle::Password
			} else {
				TextCtrlStyle::Default
			};
			let control = TextCtrl::builder(&dialog)
				.with_value(&field.value)
				.with_style(style)
				.with_size(ui::width(&dialog, FIELD_WIDTH))
				.build();
			ui::add(&layout, &control);
			control
		})
		.collect();
	let status = StaticText::builder(&dialog)
		.with_label(ui::BLANK)
		.with_size(ui::width(&dialog, FIELD_WIDTH))
		.build();
	ui::add(&layout, &status);

	let buttons = BoxSizer::builder(Orientation::Horizontal).build();
	let button = |id, label| {
		Button::builder(&dialog)
			.with_id(id)
			.with_label(label)
			.build()
	};
	let submit = button(ID_SUBMIT, form.submit);
	ui::add(&buttons, &submit);
	let alternate = form.alternate.map(|label| {
		let alternate = button(ID_ALTERNATE, label);
		ui::add(&buttons, &alternate);
		alternate
	});
	ui::add(&buttons, &button(ID_CANCEL, form.cancel));
	layout.add_sizer(&buttons, 0, SizerFlag::AlignRight, 0);
	// Created last so it never sits between a label and the control it names.
	let announcer = ui::announcer(&dialog);
	dialog.set_sizer_and_fit(layout, true);
	dialog.set_escape_id(ID_CANCEL);
	submit.set_default();
	dialog.centre();

	let state = Rc::new(RefCell::new(State {
		task: None,
		result: None,
	}));
	let fields = Rc::new(fields);

	let working = form.working;
	submit.on_click({
		let (state, fields) = (state.clone(), fields.clone());
		move |_| {
			if state.borrow().task.is_some() {
				return;
			}
			let values: Vec<String> = fields.iter().map(TextCtrl::get_value).collect();
			match validate(&values) {
				Ok(job) => {
					set_busy(&fields, status, announcer, working);
					state.borrow_mut().task = Some(Task::spawn(job));
				}
				Err((index, message)) => {
					ui::show_error(&dialog, &message);
					focus_field(&fields, index);
				}
			}
		}
	});
	if let Some(alternate) = alternate {
		let state = state.clone();
		alternate.on_click(move |_| {
			if state.borrow().task.is_none() {
				dialog.end_modal(ID_ALTERNATE);
			}
		});
	}

	let timer = Timer::new(&dialog);
	timer.on_tick({
		let (state, fields) = (state.clone(), fields.clone());
		move |_| {
			let Some(result) = state.borrow().task.as_ref().and_then(Task::poll) else {
				return;
			};
			state.borrow_mut().task = None;
			match result {
				Ok(value) => {
					state.borrow_mut().result = Some(value);
					dialog.end_modal(ID_OK);
				}
				Err(error) => {
					set_busy(&fields, status, announcer, "");
					ui::show_error(&dialog, &error.to_string());
					focus_field(&fields, 0);
				}
			}
		}
	});
	timer.start(POLL_MILLISECONDS, false);
	focus_field(&fields, 0);

	let code = dialog.show_modal();
	timer.stop();
	drop(timer);
	dialog.destroy();
	let result = state.borrow_mut().result.take();
	match result {
		Some(value) => Outcome::Submitted(value),
		None if code == ID_ALTERNATE => Outcome::Alternate,
		None => Outcome::Cancelled,
	}
}
