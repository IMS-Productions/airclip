//! The history list, what can be done with its entries, and the copies that go into it.

use crate::{
	capture::{Capture, Observed},
	clipboard::{self, SystemClipboard},
	history, ui,
};
use airclip_core::{ClipboardEvent, Core};
use anyhow::{Result, bail};
use live_region::Priority;
use quiet_list::{QuietList, Select};
use std::{
	cell::{Cell, RefCell},
	rc::Rc,
};
use uuid::Uuid;
use wxdragon::prelude::*;

const NAME: &str = "History";
/// A row under the nil ID, so an empty list still has something to read and to show focus on.
const EMPTY_ROW: &str = "No history entries";
/// Enough of an entry to recognise it in the delete confirmation.
const EXCERPT_CHARS: usize = 60;
const ID_COPY: Id = ID_HIGHEST + 20;
const ID_DELETE: Id = ID_HIGHEST + 21;
const KEY_C: i32 = 'C' as i32;

struct Inner {
	frame: Frame,
	list: QuietList<Uuid>,
	copy: Button,
	delete: Button,
	announcer: StaticText,
	core: RefCell<Option<Core>>,
	/// The core revision the list shows.
	revision: Cell<Option<u64>>,
	capture: RefCell<Capture>,
	/// The clipboard revision whose failure to save was last reported.
	unsaved: Cell<Option<u64>>,
}

#[derive(Clone)]
pub struct HistoryView(Rc<Inner>);

impl HistoryView {
	pub fn new(frame: Frame, panel: &Panel, layout: &BoxSizer, announcer: StaticText) -> Self {
		// Created just before the list, so screen readers find it.
		// No mnemonic: the list is not a tab stop to Windows, so Alt+letter would skip past it.
		ui::add(
			layout,
			&StaticText::builder(panel).with_label("History:").build(),
		);
		let list = QuietList::new(panel, NAME);
		layout.add(&list, 1, SizerFlag::All | SizerFlag::Expand, 6);
		let buttons = BoxSizer::builder(Orientation::Horizontal).build();
		let copy = Button::builder(panel).with_label("&Copy").build();
		let delete = Button::builder(panel).with_label("&Delete").build();
		ui::add(&buttons, &copy);
		ui::add(&buttons, &delete);
		layout.add_sizer(&buttons, 0, SizerFlag::All, 0);

		let view = Self(Rc::new(Inner {
			frame,
			list,
			copy,
			delete,
			announcer,
			core: RefCell::new(None),
			revision: Cell::new(None),
			capture: RefCell::new(Capture::new(None, false)),
			unsaved: Cell::new(None),
		}));
		view.enable_buttons();
		view.bind();
		view
	}

	/// The controls own their handlers, so the handlers only hold the view weakly.
	fn handler(&self, action: fn(&Self)) -> impl Fn() + 'static {
		let weak = Rc::downgrade(&self.0);
		move || {
			if let Some(inner) = weak.upgrade() {
				action(&Self(inner));
			}
		}
	}

	fn bind(&self) {
		self.0
			.list
			.on_selection_changed(self.handler(Self::enable_buttons));
		self.0.list.on_activate(self.handler(Self::copy_selected));
		self.0
			.list
			.on_context_menu(self.handler(Self::show_context_menu));
		let copy = self.handler(Self::copy_selected);
		self.0.copy.on_click(move |_| copy());
		let delete = self.handler(Self::delete_selected);
		self.0.delete.on_click(move |_| delete());

		let weak = Rc::downgrade(&self.0);
		self.0.list.on_key_down(move |event| {
			let (Some(inner), WindowEventData::Keyboard(key)) = (weak.upgrade(), event) else {
				return false;
			};
			if key.alt_down() || key.shift_down() {
				return false;
			}
			let view = Self(inner);
			let code = key.get_key_code().unwrap_or(0);
			// The key labelled Delete on a Mac keyboard is wxWidgets' Backspace.
			if cfg!(target_os = "macos") && code == WXK_BACK {
				view.delete_selected();
				return true;
			}
			match (key.control_down(), code) {
				(false, WXK_RETURN | WXK_NUMPAD_ENTER)
				| (true, KEY_C | WXK_INSERT | WXK_NUMPAD_INSERT) => view.copy_selected(),
				(false, WXK_DELETE | WXK_NUMPAD_DELETE) => view.delete_selected(),
				_ => return false,
			}
			true
		});
	}

	pub fn attach(&self, core: Core, paused: bool) {
		self.0.core.replace(Some(core));
		self.0
			.capture
			.replace(Capture::new(clipboard::revision(), paused));
		self.refresh();
	}

	pub fn paused(&self) -> bool {
		self.0.capture.borrow().paused()
	}

	pub fn set_paused(&self, paused: bool) {
		self.0.capture.borrow_mut().set_paused(paused);
	}

	/// Keeps a secret AirClip itself shows out of history, however it gets copied.
	pub fn ignore(&self, text: String) {
		self.0.capture.borrow_mut().ignore(text);
	}

	/// Saves whatever has been copied since the last call.
	pub fn record(&self) {
		let Some(core) = self.core() else {
			return;
		};
		// Reading the clipboard can run the event loop, and with it the next poll.
		let Ok(mut capture) = self.0.capture.try_borrow_mut() else {
			return;
		};
		let observed = capture.poll(&SystemClipboard);
		drop(capture);
		match observed {
			Observed::Nothing => {}
			Observed::TooLarge => self.announce("Copied text is too large for history."),
			Observed::Copy { text, revision } => {
				let event = ClipboardEvent {
					write: None,
					revision: Some(revision),
				};
				match core.observe(text, event) {
					Ok(_) => self.0.capture.borrow_mut().accept(revision),
					// Left unaccepted so it is retried, but reported only once.
					Err(error) if self.0.unsaved.replace(Some(revision)) != Some(revision) => {
						self.announce(&format!("Could not save the copied text. {error:#}"));
					}
					Err(_) => {}
				}
			}
		}
	}

	pub fn focus(&self) {
		self.0.list.set_focus();
	}

	fn core(&self) -> Option<Core> {
		self.0.core.borrow().clone()
	}

	/// Cheap enough to poll: entries are only read again after stored data changes.
	pub fn refresh(&self) {
		if let Err(error) = self.try_refresh() {
			self.announce(&format!("Could not read history. {error:#}"));
		}
	}

	fn try_refresh(&self) -> Result<()> {
		let Some(core) = self.core() else {
			return Ok(());
		};
		let revision = core.revision()?;
		if self.0.revision.get() == Some(revision) {
			return Ok(());
		}
		// Recorded before reading, so a failure is reported once rather than on every poll.
		self.0.revision.set(Some(revision));
		let mut rows: Vec<_> = core
			.history()?
			.into_iter()
			.map(|clip| (clip.id, history::label(&clip.text)))
			.collect();
		if rows.is_empty() {
			rows.push((Uuid::nil(), EMPTY_ROW.into()));
		}
		self.0.list.update_labelled(rows, Select::Keep);
		self.enable_buttons();
		Ok(())
	}

	fn selected_entry(&self) -> Option<Uuid> {
		self.0.list.selected().filter(|id| !id.is_nil())
	}

	/// Handles the context menu's commands; other IDs are ignored.
	pub fn on_menu(&self, id: Id) {
		match id {
			ID_COPY => self.copy_selected(),
			ID_DELETE => self.delete_selected(),
			_ => {}
		}
	}

	fn show_context_menu(&self) {
		if self.selected_entry().is_none() {
			return;
		}
		let mut menu = Menu::builder().build();
		menu.append(ID_COPY, "&Copy	Enter", "", ItemKind::Normal);
		menu.append(ID_DELETE, "&Delete	Del", "", ItemKind::Normal);
		self.0.list.popup_menu(&mut menu);
	}

	fn enable_buttons(&self) {
		let selected = self.selected_entry().is_some();
		// Disabling the focused button would send focus somewhere arbitrary.
		if !selected && (self.0.copy.has_focus() || self.0.delete.has_focus()) {
			self.focus();
		}
		self.0.copy.enable(selected);
		self.0.delete.enable(selected);
	}

	pub fn announce(&self, message: &str) {
		// Not High: that would cut off the reading of the row focus has just moved to.
		live_region::announce_with_priority(self.0.announcer, message, Priority::Medium);
	}

	fn fail(&self, message: &str) {
		ui::show_error(&self.0.frame, message);
		self.focus();
	}

	fn copy_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		// Anything copied since the last poll is saved before it is overwritten.
		self.record();
		let mut written = None;
		let copied = core.copy_to(id, |text, _marker| {
			let clipboard = Clipboard::get();
			if !clipboard.set_text(text) {
				bail!("the clipboard is in use by another program");
			}
			// Keeps the text available after AirClip closes.
			clipboard.flush();
			written = clipboard::revision();
			Ok(written)
		});
		// AirClip's own write, not a new copy.
		if let Some(revision) = written {
			self.0.capture.borrow_mut().accept(revision);
		}
		match copied {
			Ok(()) => self.announce("Copied."),
			Err(error) => self.fail(&format!("Could not copy. {error:#}")),
		}
	}

	fn delete_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		let entry = self.0.list.selected_label().unwrap_or_default();
		let message = format!(
			"Delete this entry from history on all your devices?

{}",
			history::excerpt(&entry, EXCERPT_CHARS)
		);
		// OK and Cancel rather than Yes and No, so that Escape works.
		let dialog = MessageDialog::builder(&self.0.frame, &message, "AirClip")
			.with_style(
				MessageDialogStyle::OK
					| MessageDialogStyle::Cancel
					| MessageDialogStyle::CancelDefault
					| MessageDialogStyle::IconQuestion,
			)
			.build();
		dialog.set_ok_cancel_labels("&Delete", "Cancel");
		if dialog.show_modal() != ID_OK {
			return self.focus();
		}
		let deleted = core.delete(id);
		match deleted {
			Ok(()) => {
				self.refresh();
				self.focus();
				self.announce("Deleted.");
			}
			Err(error) => self.fail(&format!("Could not delete. {error:#}")),
		}
	}
}
