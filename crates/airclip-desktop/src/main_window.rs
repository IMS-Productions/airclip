use crate::{
	background, clipboard, code_dialog,
	form::{self, Field, Form, Job, Outcome},
	history_view::{self, HistoryView},
	session::{self, Connection, IssuedCode, Syncing},
	setup, sound,
	task::Task,
	ui,
};
use airclip_core::{AdminSession, Core, ServerError};
use anyhow::Result;
use std::{cell::RefCell, path::PathBuf, rc::Rc};
use wx_utils::tray::{Tray, Visibility};
use wxdragon::{event::MenuEvents, prelude::*, timer::Timer};

const ID_GENERATE_CODE: Id = ID_HIGHEST + 10;
const ID_PAUSE: Id = ID_HIGHEST + 11;
const ID_TRAY: Id = ID_HIGHEST + 12;
const ID_PAIR_AGAIN: Id = ID_HIGHEST + 13;
/// Command+M is already Minimize on macOS.
const TRAY_ITEM: &str = if cfg!(target_os = "macos") {
	"Minimize to &tray\tCtrl+Shift+M"
} else {
	"Minimize to &tray\tCtrl+M"
};
const TITLE: &str = "airclip";
const PAUSED_TITLE: &str = "airclip (history paused)";
const POLL_MILLISECONDS: i32 = 200;
const START_DELAY_MILLISECONDS: i32 = 50;

struct State {
	core: Option<Core>,
	sync: Option<Syncing>,
	connection: Connection,
	/// Held in memory only.
	admin: Option<AdminSession>,
	request: Option<Task<IssuedCode>>,
	tray: Option<(Rc<Visibility>, Rc<Tray>)>,
	/// Exit was chosen from the tray, and open dialogs are being closed first.
	exiting: bool,
}

#[derive(Clone)]
struct MainWindow {
	frame: Frame,
	history: HistoryView,
	status: TextCtrl,
	announcer: StaticText,
	state: Rc<RefCell<State>>,
}

pub fn open(directory: PathBuf) {
	let frame = Frame::builder().with_title(TITLE).build();
	frame.set_size(frame.from_dip(Size::new(520, 480)));
	let panel = Panel::builder(&frame).build();
	let layout = BoxSizer::builder(Orientation::Vertical).build();
	let announcer = ui::announcer(&panel);
	let history = HistoryView::new(frame, &panel, &layout, announcer);
	ui::add(
		&layout,
		&StaticText::builder(&panel)
			.with_label("Sync status:")
			.build(),
	);
	let status = TextCtrl::builder(&panel)
		.with_value("Not set up.")
		.with_style(TextCtrlStyle::ReadOnly | TextCtrlStyle::MultiLine)
		.with_size(panel.from_dip(Size::new(480, 60)))
		.build();
	layout.add(&status, 0, SizerFlag::All | SizerFlag::Expand, 6);

	panel.set_sizer(layout, true);
	frame.centre();
	frame.show(true);

	let window = MainWindow {
		frame,
		history,
		status,
		announcer,
		state: Rc::new(RefCell::new(State {
			core: None,
			sync: None,
			connection: Connection::Connecting,
			admin: None,
			request: None,
			tray: None,
			exiting: false,
		})),
	};

	// Setup starts once the event loop runs, so cancelling it can close the window normally.
	let start = Rc::new(Timer::new(&frame));
	let poll = Rc::new(Timer::new(&frame));
	start.on_tick({
		let (window, poll) = (window.clone(), poll.clone());
		move |_| match window.start(&directory) {
			Ok(true) => {
				poll.start(POLL_MILLISECONDS, false);
			}
			Ok(false) => {
				window.frame.close(true);
			}
			Err(error) => {
				ui::show_error(
					&window.frame,
					&format!("airclip could not start. {error:#}"),
				);
				window.frame.close(true);
			}
		}
	});
	poll.on_tick({
		let window = window.clone();
		move |_| {
			window.refresh_status();
			window.report_paired_devices();
			window.play_sync_sounds();
			window.history.record();
			window.history.refresh();
			window.finish_request();
			window.finish_exit();
		}
	});
	frame.on_menu_selected({
		let window = window.clone();
		move |event| {
			window.history.on_menu(event.get_id());
			match event.get_id() {
				ID_GENERATE_CODE => window.generate_code(),
				ID_PAIR_AGAIN => window.pair_again(),
				ID_PAUSE => window.toggle_pause(),
				ID_TRAY => window.hide_to_tray(),
				_ => {}
			}
		}
	});
	frame.on_close({
		let (window, start) = (window.clone(), start.clone());
		move |event| {
			start.stop();
			poll.stop();
			// Dropping the handle asks the worker to stop without blocking the UI thread.
			window.state.borrow_mut().sync = None;
			event.skip(true);
		}
	});
	start.start(START_DELAY_MILLISECONDS, true);
}

impl MainWindow {
	/// Returns false if the user cancelled setup.
	fn start(&self, directory: &std::path::Path) -> Result<bool> {
		let core = match session::open_saved(directory)? {
			Some(core) => core,
			None => {
				let Some(configured) = setup::run(&self.frame) else {
					return Ok(false);
				};
				self.state.borrow_mut().admin = configured.admin;
				Core::open(directory, Some(configured.pairing))?
			}
		};
		let sync = Syncing::start(&core)?;
		let paused = session::history_paused(&core)?;
		self.history.attach(core.clone(), paused);
		{
			let mut state = self.state.borrow_mut();
			state.core = Some(core);
			state.sync = Some(sync);
		}
		self.add_menus();
		self.add_tray();
		self.show_paused(paused);
		self.status.set_value(Connection::Connecting.describe());
		self.history.focus();
		if paused {
			self.history.announce("History paused.");
		}
		Ok(true)
	}

	/// Everything that acts on an entry or the clipboard lives here, not on the panel.
	fn add_menus(&self) {
		let file = Menu::builder().build();
		file.append(
			ID_TRAY,
			TRAY_ITEM,
			"Hide the window and keep running",
			ItemKind::Normal,
		);
		let mut bar = MenuBar::builder().append(file, "&File");
		let entries = Menu::builder().build();
		history_view::append_commands(&entries);
		if clipboard::SUPPORTED {
			entries.append_separator();
			entries.append(
				ID_PAUSE,
				"&Pause history",
				"Stop adding copied text to history",
				ItemKind::Check,
			);
		}
		bar = bar.append(entries, "&Clipboard");
		let server = Menu::builder().build();
		server.append(
			ID_GENERATE_CODE,
			"&Generate one-time code...",
			"Create a code that pairs another device",
			ItemKind::Normal,
		);
		server.append(
			ID_PAIR_AGAIN,
			"&Pair again...",
			"Reconnect after this device was revoked or the server was reset",
			ItemKind::Normal,
		);
		self.frame
			.set_menu_bar(bar.append(server, "&Server").build());
		self.offer_pairing(false);
		self.history.enable_commands();
		self.frame.layout();
	}

	fn add_tray(&self) {
		let visibility = Rc::new(Visibility::new(self.frame));
		let (clicked, toggled) = (self.clone(), self.clone());
		let tray = Tray::builder(TITLE)
			.on_click(move || clicked.show_from_tray())
			.on_show_hide(move || {
				if background::is_hidden(toggled.frame) {
					toggled.show_from_tray();
				} else {
					toggled.hide_to_tray();
				}
			})
			.build(&self.frame);
		let window = self.clone();
		tray.on_exit(move || {
			// This runs in the icon's own menu handler, and closing the frame deletes the icon,
			// so the poll timer does the closing.
			window.state.borrow_mut().exiting = true;
		});
		self.state.borrow_mut().tray = Some((visibility, Rc::new(tray)));
	}

	fn visibility(&self) -> Option<Rc<Visibility>> {
		let state = self.state.borrow();
		state
			.tray
			.as_ref()
			.map(|(visibility, _)| visibility.clone())
	}

	fn hide_to_tray(&self) {
		if let Some(visibility) = self.visibility() {
			background::hide(&visibility, self.frame);
		}
	}

	fn show_from_tray(&self) {
		let Some(visibility) = self.visibility() else {
			return;
		};
		// An open dialog gets focus back instead of the list behind it.
		let in_dialog = visibility.has_dialog();
		background::show(&visibility);
		if !in_dialog {
			self.history.focus();
		}
	}

	/// Closing the frame under a modal dialog upsets wxWidgets, so dialogs go first.
	fn finish_exit(&self) {
		if !self.state.borrow().exiting {
			return;
		}
		if let Some(visibility) = self.visibility()
			&& !visibility.close_dialog()
		{
			self.frame.close(true);
		}
	}

	fn toggle_pause(&self) {
		// Whatever was copied before pausing is still saved.
		self.history.record();
		let paused = !self.history.paused();
		self.history.set_paused(paused);
		self.show_paused(paused);
		self.history.announce(if paused {
			"History paused."
		} else {
			"History resumed."
		});
		let core = self.state.borrow().core.clone();
		if let Some(core) = core
			&& let Err(error) = session::set_history_paused(&core, paused)
		{
			ui::show_error(
				&self.frame,
				&format!("Could not remember this setting. {error:#}"),
			);
			self.history.focus();
		}
	}

	fn show_paused(&self, paused: bool) {
		if clipboard::SUPPORTED
			&& let Some(bar) = self.frame.get_menu_bar()
		{
			bar.check_item(ID_PAUSE, paused);
		}
		self.frame
			.set_title(if paused { PAUSED_TITLE } else { TITLE });
	}

	fn announce(&self, message: &str) {
		live_region::announce(self.announcer, message);
	}

	fn refresh_status(&self) {
		let polled = self.state.borrow_mut().sync.as_mut().map(Syncing::poll);
		let status = match polled {
			Some(Ok(status)) => status,
			Some(Err(error)) => {
				// Dropped first: the message box runs its own event loop, and this timer with it.
				self.state.borrow_mut().sync = None;
				ui::show_error(&self.frame, &format!("Sync stopped. {error:#}"));
				return self.history.focus();
			}
			None => return,
		};
		let connection = {
			let mut state = self.state.borrow_mut();
			let next = state.connection.next(&status);
			if next == state.connection {
				return;
			}
			state.connection = next;
			next
		};
		self.status.set_value(connection.describe());
		self.offer_pairing(connection.needs_pairing());
		if connection == Connection::Connected {
			sound::connected();
		}
		if connection.worth_announcing() {
			self.announce(connection.describe());
		}
	}

	fn offer_pairing(&self, offered: bool) {
		if let Some(bar) = self.frame.get_menu_bar() {
			bar.enable_item(ID_PAIR_AGAIN, offered);
		}
	}

	fn pair_again(&self) {
		let (core, sync) = {
			let mut state = self.state.borrow_mut();
			if !state.connection.needs_pairing() {
				return;
			}
			(state.core.clone(), state.sync.take())
		};
		let Some(core) = core else {
			return;
		};
		let result = sync
			.map_or(Ok(()), |mut sync| sync.stop())
			.and_then(|()| core.server_address())
			.and_then(|server| {
				let Some(repaired) = setup::pair_again(&self.frame, &core, server) else {
					return Ok(());
				};
				let sync = Syncing::after_pairing(&core)?;
				let mut state = self.state.borrow_mut();
				state.admin = repaired.admin;
				state.sync = Some(sync);
				Ok(())
			});
		if let Err(error) = result {
			ui::show_error(&self.frame, &format!("{error:#}"));
		}
		self.history.focus();
	}

	fn report_paired_devices(&self) {
		let names = self
			.state
			.borrow()
			.sync
			.as_ref()
			.map(Syncing::take_paired_devices)
			.unwrap_or_default();
		if !names.is_empty() {
			self.announce(&format!("New device paired: {}.", names.join(", ")));
		}
	}

	/// At most once each per poll, so catching up does not sound once per entry.
	fn play_sync_sounds(&self) {
		let changes = self
			.state
			.borrow()
			.sync
			.as_ref()
			.map(Syncing::take_changes)
			.unwrap_or_default();
		if changes.added {
			sound::clip_sync();
		}
		if changes.deleted {
			sound::delete();
		}
	}

	fn generate_code(&self) {
		let admin = {
			let state = self.state.borrow();
			if state.request.is_some() {
				return;
			}
			state.admin.clone()
		};
		match admin {
			Some(admin) => {
				self.announce("Generating a one-time code…");
				self.state.borrow_mut().request =
					Some(Task::spawn(move || session::issue_code(admin)));
			}
			None => self.sign_in_for_code(),
		}
	}

	fn finish_request(&self) {
		let result = self.state.borrow().request.as_ref().and_then(Task::poll);
		let Some(result) = result else {
			return;
		};
		self.state.borrow_mut().request = None;
		match result {
			Ok(issued) => self.show_code(issued),
			Err(error) if session::is_error(&error, ServerError::SessionExpired) => {
				self.state.borrow_mut().admin = None;
				self.sign_in_for_code();
			}
			Err(error) => {
				ui::show_error(&self.frame, &error.to_string());
				self.history.focus();
			}
		}
	}

	fn show_code(&self, issued: IssuedCode) {
		self.state.borrow_mut().admin = Some(issued.admin.clone());
		self.history.ignore(&issued.code);
		code_dialog::show(&self.frame, &issued);
		self.history.focus();
	}

	fn sign_in_for_code(&self) {
		let server = self.state.borrow().core.as_ref().map(Core::server_address);
		let server = match server {
			Some(Ok(server)) => server,
			Some(Err(error)) => return ui::show_error(&self.frame, &error.to_string()),
			None => return,
		};
		let form = Form {
			title: "Administrator sign in",
			intro: "Enter the master password to generate a one-time code. It is not saved.",
			fields: vec![Field::password("&Master password:")],
			submit: "&Generate code",
			alternate: None,
			cancel: "Cancel",
			working: "Signing in…",
		};
		let address = server.clone();
		let outcome = form::show(&self.frame, form, move |values| {
			let (server, password) = (address.clone(), setup::require_password(values)?);
			Ok(Box::new(move || match server.log_in(&password) {
				Ok(admin) => session::issue_code(admin).map(Some),
				// Devices paired from the server's command line can exist before a password does.
				Err(error) if session::is_error(&error, ServerError::NotSetUp) => Ok(None),
				Err(error) => Err(error),
			}) as Job<_>)
		});
		let issued = match outcome {
			Outcome::Submitted(Some(issued)) => Some(issued),
			Outcome::Submitted(None) => {
				match setup::new_password(&self.frame, server, session::issue_code) {
					Some(Some(issued)) => Some(issued),
					Some(None) => {
						ui::show_error(&self.frame, &ServerError::AlreadySetUp.to_string());
						None
					}
					None => None,
				}
			}
			_ => None,
		};
		match issued {
			Some(issued) => self.show_code(issued),
			None => self.history.focus(),
		}
	}
}
