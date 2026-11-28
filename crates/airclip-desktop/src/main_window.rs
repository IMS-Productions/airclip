use crate::{
	code_dialog,
	form::{self, Field, Form, Job, Outcome},
	session::{self, Connection, IssuedCode},
	setup,
	task::Task,
	ui,
};
use airclip_core::{AdminSession, Core, ServerError, SyncHandle};
use anyhow::Result;
use std::{cell::RefCell, path::PathBuf, rc::Rc};
use wxdragon::{event::MenuEvents, prelude::*, timer::Timer};

const ID_GENERATE_CODE: Id = ID_HIGHEST + 10;
const POLL_MILLISECONDS: i32 = 200;
const START_DELAY_MILLISECONDS: i32 = 50;

struct State {
	core: Option<Core>,
	sync: Option<SyncHandle>,
	connection: Connection,
	/// Held in memory only.
	admin: Option<AdminSession>,
	request: Option<Task<IssuedCode>>,
}

#[derive(Clone)]
struct MainWindow {
	frame: Frame,
	status: TextCtrl,
	announcer: StaticText,
	state: Rc<RefCell<State>>,
}

pub fn open(directory: PathBuf) {
	let frame = Frame::builder().with_title("AirClip").build();
	frame.set_size(frame.from_dip(Size::new(520, 200)));
	let panel = Panel::builder(&frame).build();
	let layout = BoxSizer::builder(Orientation::Vertical).build();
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

	let announcer = ui::announcer(&panel);
	panel.set_sizer(layout, true);
	frame.centre();
	frame.show(true);

	let window = MainWindow {
		frame,
		status,
		announcer,
		state: Rc::new(RefCell::new(State {
			core: None,
			sync: None,
			connection: Connection::Connecting,
			admin: None,
			request: None,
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
					&format!("AirClip could not start. {error:#}"),
				);
				window.frame.close(true);
			}
		}
	});
	poll.on_tick({
		let window = window.clone();
		move |_| {
			window.refresh_status();
			window.finish_request();
		}
	});
	frame.on_menu_selected({
		let window = window.clone();
		move |event| {
			if event.get_id() == ID_GENERATE_CODE {
				window.generate_code();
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
		let sync = core.start_sync()?;
		{
			let mut state = self.state.borrow_mut();
			state.core = Some(core);
			state.sync = Some(sync);
		}
		self.add_server_menu();
		self.status.set_value(Connection::Connecting.describe());
		self.status.set_focus();
		Ok(true)
	}

	fn add_server_menu(&self) {
		let server = Menu::builder().build();
		server.append(
			ID_GENERATE_CODE,
			"&Generate one-time code...",
			"Create a code that pairs another device",
			ItemKind::Normal,
		);
		self.frame
			.set_menu_bar(MenuBar::builder().append(server, "&Server").build());
		self.frame.layout();
	}

	fn announce(&self, message: &str) {
		live_region::announce(self.announcer, message);
	}

	fn refresh_status(&self) {
		let connection = {
			let mut state = self.state.borrow_mut();
			let Some(status) = state.sync.as_ref().map(SyncHandle::status) else {
				return;
			};
			let next = state.connection.next(&status);
			if next == state.connection {
				return;
			}
			state.connection = next;
			next
		};
		self.status.set_value(connection.describe());
		if connection.worth_announcing() {
			self.announce(connection.describe());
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
				self.status.set_focus();
			}
		}
	}

	fn show_code(&self, issued: IssuedCode) {
		self.state.borrow_mut().admin = Some(issued.admin.clone());
		code_dialog::show(&self.frame, &issued);
		self.status.set_focus();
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
			None => self.status.set_focus(),
		}
	}
}
