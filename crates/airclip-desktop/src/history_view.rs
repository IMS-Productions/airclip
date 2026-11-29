//! The history list, what can be done with its entries, and the copies that go into it.

use crate::{
	capture::{Capture, Observed},
	clipboard::{self, SystemClipboard},
	entry_dialogs, history, ui,
};
use airclip_core::{ClipboardEvent, Core, excerpt};
use anyhow::{Result, bail};
use live_region::Priority;
use quiet_list::{QuietList, Select};
use std::{
	cell::{Cell, RefCell},
	collections::HashMap,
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
const ID_VIEW: Id = ID_HIGHEST + 21;
const ID_RENAME: Id = ID_HIGHEST + 22;
const ID_LOCK: Id = ID_HIGHEST + 23;
const ID_DELETE: Id = ID_HIGHEST + 24;
const COMMANDS: [Id; 5] = [ID_COPY, ID_VIEW, ID_RENAME, ID_LOCK, ID_DELETE];
const KEY_C: i32 = 'C' as i32;
const COPY_ITEM: &str = if cfg!(target_os = "macos") {
	"&Copy (Command+C)"
} else {
	"&Copy (Ctrl+C)"
};

/// The entry commands, for the menu bar and the context menu.
///
/// Keys in parentheses are handled by the list: as menu accelerators they would also act while
/// another control has focus.
pub fn append_commands(menu: &Menu) {
	for (id, label) in [
		(ID_COPY, COPY_ITEM),
		(ID_VIEW, "&Show contents (Enter)"),
		(ID_RENAME, "&Rename...\tF2"),
		(ID_LOCK, "&Lock entry...\tCtrl+L"),
		(ID_DELETE, "&Delete (Del)"),
	] {
		menu.append(id, label, "", ItemKind::Normal);
	}
}

/// What the commands need to know about a listed entry.
struct Entry {
	name: Option<String>,
	locked: bool,
}

struct Inner {
	frame: Frame,
	list: QuietList<Uuid>,
	announcer: StaticText,
	core: RefCell<Option<Core>>,
	entries: RefCell<HashMap<Uuid, Entry>>,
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
		list.set_start_at_end(true);
		layout.add(&list, 1, SizerFlag::All | SizerFlag::Expand, 6);

		let view = Self(Rc::new(Inner {
			frame,
			list,
			announcer,
			core: RefCell::new(None),
			entries: RefCell::default(),
			revision: Cell::new(None),
			capture: RefCell::new(Capture::new(None, false)),
			unsaved: Cell::new(None),
		}));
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
			.on_selection_changed(self.handler(Self::enable_commands));
		self.0.list.on_activate(self.handler(Self::show_selected));
		self.0
			.list
			.on_context_menu(self.handler(Self::show_context_menu));

		let weak = Rc::downgrade(&self.0);
		self.0.list.on_key_down(move |event| {
			let (Some(inner), WindowEventData::Keyboard(key)) = (weak.upgrade(), event) else {
				return false;
			};
			if key.alt_down() {
				return false;
			}
			let view = Self(inner);
			let code = key.get_key_code().unwrap_or(0);
			if key.shift_down() {
				// Left alone, macOS takes Shift+Enter as activating the row.
				return matches!(code, WXK_RETURN | WXK_NUMPAD_ENTER);
			}
			// The key labelled Delete on a Mac keyboard is wxWidgets' Backspace.
			if cfg!(target_os = "macos") && code == WXK_BACK {
				view.delete_selected();
				return true;
			}
			match (key.control_down(), code) {
				(false, WXK_RETURN | WXK_NUMPAD_ENTER) => view.show_selected(),
				(true, KEY_C | WXK_INSERT | WXK_NUMPAD_INSERT) => view.copy_selected(),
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

	/// Keeps a secret AirClip itself handled out of history, however it gets copied.
	pub fn ignore(&self, text: &str) {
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
		let clips = core.history()?;
		// The core lists the newest first.
		let mut rows: Vec<_> = clips
			.iter()
			.rev()
			.map(|clip| (clip.id, history::label(clip)))
			.collect();
		self.0.entries.replace(
			clips
				.into_iter()
				.map(|clip| {
					let locked = clip.content.text().is_none();
					(
						clip.id,
						Entry {
							name: clip.name,
							locked,
						},
					)
				})
				.collect(),
		);
		if rows.is_empty() {
			rows.push((Uuid::nil(), EMPTY_ROW.into()));
		}
		// Leaving the placeholder row, start on the newest entry rather than the oldest.
		let select = if self.selected_entry().is_some() {
			Select::Keep
		} else {
			Select::Start
		};
		self.0.list.update_labelled(rows, select);
		self.enable_commands();
		Ok(())
	}

	fn selected_entry(&self) -> Option<Uuid> {
		self.0.list.selected().filter(|id| !id.is_nil())
	}

	fn locked(&self, id: Uuid) -> bool {
		self.0
			.entries
			.borrow()
			.get(&id)
			.is_some_and(|entry| entry.locked)
	}

	/// Whether a command applies to the selected entry.
	fn applies(&self, command: Id) -> bool {
		self.selected_entry()
			.is_some_and(|id| command != ID_LOCK || !self.locked(id))
	}

	pub fn enable_commands(&self) {
		if let Some(bar) = self.0.frame.get_menu_bar() {
			for command in COMMANDS {
				bar.enable_item(command, self.applies(command));
			}
		}
	}

	/// Handles the entry commands; other IDs are ignored.
	pub fn on_menu(&self, id: Id) {
		match id {
			ID_COPY => self.copy_selected(),
			ID_VIEW => self.show_selected(),
			ID_RENAME => self.rename_selected(),
			ID_LOCK => self.lock_selected(),
			ID_DELETE => self.delete_selected(),
			_ => {}
		}
	}

	fn show_context_menu(&self) {
		if self.selected_entry().is_none() {
			return;
		}
		let mut menu = Menu::builder().build();
		append_commands(&menu);
		for command in COMMANDS {
			menu.enable_item(command, self.applies(command));
		}
		self.0.list.popup_menu(&mut menu);
	}

	pub fn announce(&self, message: &str) {
		// Not High: that would cut off the reading of the row focus has just moved to.
		live_region::announce_with_priority(self.0.announcer, message, Priority::Medium);
	}

	fn fail(&self, message: &str) {
		ui::show_error(&self.0.frame, message);
		self.focus();
	}

	/// The selected entry's text, asking for its password if it is locked.
	fn read(&self, core: &Core, id: Uuid) -> Option<String> {
		if self.locked(id) {
			let text = entry_dialogs::ask_password(&self.0.frame, core, id);
			self.focus();
			return text;
		}
		match core.unlock_text(id, "") {
			Ok(text) => Some(text),
			Err(error) => {
				self.fail(&format!("Could not read the entry. {error:#}"));
				None
			}
		}
	}

	fn copy_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		let secret = self.locked(id);
		let Some(text) = self.read(&core, id) else {
			return;
		};
		// Anything copied since the last poll is saved before it is overwritten.
		self.record();
		if secret {
			self.ignore(&text);
		}
		let mut written = None;
		let copied = core.copy_text(&text, |text, _marker| {
			let stored = if secret {
				clipboard::set_private(&self.0.frame, text)
			} else {
				clipboard::set(text)
			};
			if !stored {
				bail!("the clipboard is in use by another program");
			}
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

	fn show_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		let secret = self.locked(id);
		let Some(text) = self.read(&core, id) else {
			return;
		};
		if secret {
			self.ignore(&text);
		}
		entry_dialogs::show_contents(&self.0.frame, &text);
		self.focus();
	}

	fn rename_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		let name = self
			.0
			.entries
			.borrow()
			.get(&id)
			.and_then(|entry| entry.name.clone())
			.unwrap_or_default();
		let renamed = entry_dialogs::rename(&self.0.frame, &core, id, &name);
		self.refresh();
		self.focus();
		match renamed {
			Some(name) if name.is_empty() => self.announce("Name removed."),
			Some(name) => self.announce(&format!("Renamed to {name}.")),
			None => {}
		}
	}

	fn lock_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		if self.locked(id) {
			return;
		}
		let text = core.unlock_text(id, "").ok();
		let locked = entry_dialogs::lock(&self.0.frame, &core, id);
		self.refresh();
		self.focus();
		if locked {
			// The same text may still be on its way back to the clipboard.
			if let Some(text) = text {
				self.ignore(&text);
			}
			self.announce("Entry locked.");
		}
	}

	fn delete_selected(&self) {
		let (Some(core), Some(id)) = (self.core(), self.selected_entry()) else {
			return;
		};
		let entry = self.0.list.selected_label().unwrap_or_default();
		let message = format!(
			"Delete this entry from history on all your devices?\n\n{}",
			excerpt(&entry, EXCERPT_CHARS)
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
		match core.delete(id) {
			Ok(()) => {
				self.refresh();
				self.focus();
				self.announce("Deleted.");
			}
			Err(error) => self.fail(&format!("Could not delete. {error:#}")),
		}
	}
}
