//! The dialogs for first-run setup, pairing, and pairing again.

use crate::{
	form::{self, Field, Form, Invalid, Job, Outcome},
	session, sound, ui,
};
use airclip_core::{AdminSession, Core, Pairing, ServerAddress, ServerError};
use wxdragon::prelude::*;

/// The TLS proxy's port, not the server's plain-HTTP `DEFAULT_PORT`.
const HTTPS_PORT: u16 = 443;

pub struct Configured {
	pub pairing: Pairing,
	pub admin: Option<AdminSession>,
}

/// Returns `None` if the user cancels. The host and port survive every retry and "Back".
pub fn run(parent: &dyn WxWidget) -> Option<Configured> {
	let mut host = String::new();
	let mut port = HTTPS_PORT.to_string();
	loop {
		let (server, password_set, entered_host, entered_port) = connect(parent, &host, &port)?;
		(host, port) = (entered_host, entered_port);
		if let Some(configured) = authenticate(parent, server, password_set) {
			return Some(configured);
		}
	}
}

fn connect(
	parent: &dyn WxWidget,
	host: &str,
	port: &str,
) -> Option<(ServerAddress, bool, String, String)> {
	let form = Form {
		title: "Connect to airclip server",
		intro: "Enter the address of your airclip server. It must be reachable over HTTPS.",
		fields: vec![
			Field::text("Server &host:", host),
			Field::text("Server &port:", port),
		],
		submit: "&Connect",
		alternate: None,
		cancel: "Cancel",
		working: "Connecting to the server…",
	};
	let outcome = form::show(parent, form, |values| {
		let (host, port) = (values[0].clone(), values[1].clone());
		let server = session::server_from_input(&host, &port).map_err(|error| {
			let field = usize::from(port.trim().parse::<u16>().map_or(true, |port| port == 0));
			(field, error.to_string())
		})?;
		Ok(Box::new(move || {
			let password_set = server.master_password_set()?;
			Ok((server, password_set, host, port))
		}) as Job<_>)
	});
	match outcome {
		Outcome::Submitted(connected) => Some(connected),
		_ => None,
	}
}

/// Returns `None` to go back to the server address.
fn authenticate(
	parent: &dyn WxWidget,
	server: ServerAddress,
	mut password_set: bool,
) -> Option<Configured> {
	loop {
		if !password_set {
			match new_password(parent, server.clone(), pair_this_device)? {
				Some(configured) => return Some(configured),
				None => {
					ui::show_error(parent, &ServerError::AlreadySetUp.to_string());
					password_set = true;
					continue;
				}
			}
		}
		match sign_in(parent, server.clone()) {
			Outcome::Submitted(configured) => return Some(configured),
			Outcome::Alternate => {
				if let Some(pairing) = pair_with_code(parent, server.clone()) {
					return Some(Configured {
						pairing,
						admin: None,
					});
				}
			}
			Outcome::Cancelled => return None,
		}
	}
}

fn pair_this_device(admin: AdminSession) -> anyhow::Result<Configured> {
	Ok(Configured {
		pairing: session::pair_as_admin(&admin)?,
		admin: Some(admin),
	})
}

/// `then` runs on the worker thread once the password exists. The inner `None` means
/// another administrator created a different password first.
pub fn new_password<T: Send + 'static>(
	parent: &dyn WxWidget,
	server: ServerAddress,
	then: impl Fn(AdminSession) -> anyhow::Result<T> + Clone + Send + 'static,
) -> Option<Option<T>> {
	let form = Form {
		title: "Set master password",
		intro: "This server has no master password. Create one to protect administration. It cannot be recovered and is not saved on this device.",
		fields: vec![
			Field::password("&Master password:"),
			Field::password("Con&firm master password:"),
		],
		submit: "&Set password",
		alternate: None,
		cancel: "Back",
		working: "Setting the master password…",
	};
	let outcome = form::show(parent, form, move |values| {
		session::check_new_password(&values[0], &values[1])?;
		let (server, password, then) = (server.clone(), values[0].clone(), then.clone());
		Ok(Box::new(move || {
			server
				.create_master_password(&password)?
				.map(then)
				.transpose()
		}) as Job<_>)
	});
	match outcome {
		Outcome::Submitted(result) => Some(result),
		_ => None,
	}
}

pub fn require_password(values: &[String]) -> Result<String, Invalid> {
	if values[0].is_empty() {
		Err((0, "Enter the master password.".into()))
	} else {
		Ok(values[0].clone())
	}
}

fn sign_in(parent: &dyn WxWidget, server: ServerAddress) -> Outcome<Configured> {
	let form = Form {
		title: "Pair this device",
		intro: "Sign in with the master password, or pair with a one-time code from a device that is already set up.",
		fields: vec![Field::password("&Master password:")],
		submit: "&Sign in and pair",
		alternate: Some("Pair with a &one-time code"),
		cancel: "Back",
		working: "Signing in and pairing…",
	};
	form::show(parent, form, move |values| {
		let (server, password) = (server.clone(), require_password(values)?);
		Ok(Box::new(move || pair_this_device(server.log_in(&password)?)) as Job<_>)
	})
}

fn pair_with_code(parent: &dyn WxWidget, server: ServerAddress) -> Option<Pairing> {
	code_form(parent, move |code| session::pair_with_code(&server, code))
}

/// `redeem` runs on the worker thread with the entered code.
fn code_form<T: Send + 'static>(
	parent: &dyn WxWidget,
	redeem: impl Fn(&str) -> anyhow::Result<T> + Clone + Send + 'static,
) -> Option<T> {
	let form = Form {
		title: "Pair with a one-time code",
		intro: "On a device that is already set up, choose Server, then Generate one-time code. Enter that code here before it expires.",
		fields: vec![Field::text("One-time &code:", "")],
		submit: "&Pair",
		alternate: None,
		cancel: "Back",
		working: "Pairing this device…",
	};
	let outcome = form::show(parent, form, move |values| {
		let (redeem, code) = (redeem.clone(), values[0].clone());
		if code.trim().is_empty() {
			return Err((0, "Enter the one-time code.".into()));
		}
		Ok(Box::new(move || redeem(&code)) as Job<_>)
	});
	match outcome {
		Outcome::Submitted(redeemed) => {
			sound::auth_success();
			Some(redeemed)
		}
		_ => None,
	}
}

pub struct Repaired {
	/// Set when the master password was used.
	pub admin: Option<AdminSession>,
}

/// Pairs this device with its saved server again. Sync must be stopped. Returns `None` if the
/// user cancels.
pub fn pair_again(parent: &dyn WxWidget, core: &Core, server: ServerAddress) -> Option<Repaired> {
	loop {
		let form = Form {
			title: "Pair this device again",
			intro: "Sign in with the master password of the same server, or use a one-time code. History on this device is kept. If the server was reset, earlier entries stay on this device only.",
			fields: vec![Field::password("&Master password:")],
			submit: "&Sign in and pair",
			alternate: Some("Pair with a &one-time code"),
			cancel: "Cancel",
			working: "Signing in and pairing…",
		};
		let (address, client) = (server.clone(), core.clone());
		let outcome = form::show(parent, form, move |values| {
			let (server, password) = (address.clone(), require_password(values)?);
			let core = client.clone();
			Ok(Box::new(move || match server.log_in(&password) {
				Ok(admin) => {
					session::repair_as_admin(&core, &admin)?;
					Ok(Some(admin))
				}
				// A reset server has no master password yet.
				Err(error) if session::is_error(&error, ServerError::NotSetUp) => Ok(None),
				Err(error) => Err(error),
			}) as Job<_>)
		});
		match outcome {
			Outcome::Submitted(Some(admin)) => return Some(Repaired { admin: Some(admin) }),
			Outcome::Submitted(None) => {
				let client = core.clone();
				let created = new_password(parent, server.clone(), move |admin| {
					session::repair_as_admin(&client, &admin)?;
					Ok(admin)
				});
				match created {
					Some(Some(admin)) => return Some(Repaired { admin: Some(admin) }),
					Some(None) => ui::show_error(parent, &ServerError::AlreadySetUp.to_string()),
					None => {}
				}
			}
			Outcome::Alternate => {
				let client = core.clone();
				let redeem = move |code: &str| session::repair_with_code(&client, code);
				if code_form(parent, redeem).is_some() {
					return Some(Repaired { admin: None });
				}
			}
			Outcome::Cancelled => return None,
		}
	}
}
