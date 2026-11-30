use airclip_core::{
	AdminSession, Clip, Core, Pairing, ServerAddress, ServerError, SyncHandle, SyncStatus, excerpt,
};
use airclip_protocol::{
	MAX_DEVICE_NAME_BYTES, MAX_TEXT_BYTES, MIN_PASSWORD_CHARS, acceptable_new_password,
};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
	path::PathBuf,
	sync::{Mutex, MutexGuard},
};
use uuid::Uuid;

const PREVIEW_CHARS: usize = 120;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
	/// Replies with the server's origin and whether it has a master password.
	CheckServer {
		server: Server,
	},
	/// Replies with a credential: an opaque string for the host to keep secret.
	Pair {
		server: Server,
		method: Method,
		secret: String,
		device_name: String,
	},
	Open {
		directory: PathBuf,
		credential: String,
		/// First setup: remove whatever an earlier pairing left in the directory.
		#[serde(default)]
		fresh: bool,
		/// Paired again: replay the server's history in case it was replaced.
		#[serde(default)]
		repaired: bool,
	},
	Start,
	/// Waits for the sync worker to finish.
	Stop,
	Poll,
	History,
	/// The full text. A locked entry needs its password.
	Text {
		id: Uuid,
		#[serde(default)]
		password: String,
	},
	/// Adds text to history, to be uploaded when sync can.
	Capture {
		text: String,
	},
	Delete {
		id: Uuid,
	},
	/// A blank name removes the name.
	Rename {
		id: Uuid,
		name: String,
	},
	/// Slow by design. There is no way back and no password recovery.
	Lock {
		id: Uuid,
		password: String,
	},
	/// A code that pairs another device. Without a password, uses the session from an earlier
	/// sign-in, and fails with `sign_in` if there is none.
	PairingCode {
		#[serde(default)]
		password: Option<String>,
		/// Sets the password first, on a server that has none.
		#[serde(default)]
		create: bool,
	},
	Close,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub enum Server {
	/// The one a saved credential belongs to.
	Saved { credential: String },
	Entered {
		host: String,
		port: String,
		#[serde(default)]
		ca_pem: Option<String>,
	},
}

impl Server {
	fn address(self) -> Result<ServerAddress> {
		match self {
			Self::Saved { credential } => {
				let pairing = decode(&credential)?;
				ServerAddress::from_url(&pairing.server_url, pairing.trusted_ca_pem)
			}
			Self::Entered { host, port, ca_pem } => {
				let Ok(port) = port.trim().parse::<u16>() else {
					bail!("Enter a port from 1 to 65535.");
				};
				ServerAddress::new(&host, port, ca_pem)
			}
		}
	}
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
	/// A one-time code from a device that is already set up.
	Code,
	/// The master password.
	Password,
	/// Creates the master password on a server that has none.
	NewPassword,
}

/// Another administrator set a different master password first.
#[derive(Debug)]
struct PasswordTaken;

impl std::fmt::Display for PasswordTaken {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		ServerError::AlreadySetUp.fmt(formatter)
	}
}

impl std::error::Error for PasswordTaken {}

/// There is no usable admin session, so the master password is needed.
#[derive(Debug)]
struct SignInNeeded;

impl std::fmt::Display for SignInNeeded {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("Enter the master password.")
	}
}

impl std::error::Error for SignInNeeded {}

#[derive(Default)]
pub struct State {
	core: Option<Core>,
	sync: Option<SyncHandle>,
	/// Held in memory only. It outlives `close`, so pairing again keeps it.
	admin: Option<AdminSession>,
}

impl State {
	fn core(&self) -> Result<Core> {
		self.core.clone().context("history is not open")
	}

	fn stop(&mut self) -> Result<()> {
		self.sync.take().map_or(Ok(()), SyncHandle::shutdown)
	}

	pub fn close(&mut self) -> Result<()> {
		let stopped = self.stop();
		self.core = None;
		stopped
	}
}

pub fn reply(result: Result<Value>) -> String {
	match result {
		Ok(value) => json!({ "ok": value }),
		Err(error) => {
			let server = error.downcast_ref::<ServerError>();
			let kind = if error.is::<PasswordTaken>() {
				"already_set_up"
			} else if server == Some(&ServerError::NotSetUp) {
				"not_set_up"
			} else if error.is::<SignInNeeded>() {
				"sign_in"
			} else {
				"other"
			};
			// A server error's own message is written for people; its causes are not.
			let message = if server.is_some() {
				error.to_string()
			} else {
				format!("{error:#}")
			};
			json!({ "error": { "kind": kind, "message": message } })
		}
	}
	.to_string()
}

fn lock(state: &Mutex<State>) -> Result<MutexGuard<'_, State>> {
	state
		.lock()
		.map_err(|_| anyhow::anyhow!("client state lock poisoned"))
}

pub fn handle(state: &Mutex<State>, request: Request) -> Result<Value> {
	Ok(match request {
		Request::CheckServer { server } => {
			let server = server.address()?;
			let password_set = server.master_password_set()?;
			json!({ "url": server.url(), "password_set": password_set })
		}
		Request::Pair {
			server,
			method,
			secret,
			device_name,
		} => {
			let (pairing, admin) = pair(&server.address()?, method, &secret, trimmed(device_name))?;
			if admin.is_some() {
				lock(state)?.admin = admin;
			}
			Value::String(serde_json::to_string(&pairing)?)
		}
		Request::Open {
			directory,
			credential,
			fresh,
			repaired,
		} => {
			let pairing = decode(&credential)?;
			let mut state = lock(state)?;
			state.close()?;
			if fresh {
				match std::fs::remove_dir_all(&directory) {
					Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
						return Err(error).context("remove old history");
					}
					_ => {}
				}
			}
			let core = Core::open_with_credential(directory, pairing)?;
			if repaired {
				core.accept_new_stream()?;
			}
			state.core = Some(core);
			Value::Null
		}
		Request::Start => {
			let mut state = lock(state)?;
			if state.sync.is_none() {
				state.sync = Some(state.core()?.start_sync()?);
			}
			Value::Null
		}
		Request::Stop => {
			lock(state)?.stop()?;
			Value::Null
		}
		Request::Poll => {
			let state = lock(state)?;
			let core = state.core()?;
			let sync = state.sync.as_ref();
			let (status, reason) = describe(sync.map_or(SyncStatus::Stopped, SyncHandle::status));
			// Each of these is reported once.
			let changes = sync.map(SyncHandle::take_changes).unwrap_or_default();
			let paired = sync
				.map(SyncHandle::take_paired_devices)
				.unwrap_or_default();
			json!({
				"status": status,
				"reason": reason,
				"revision": core.revision()?,
				"pending": core.pending_count()?,
				"added": changes.added,
				"deleted": changes.deleted,
				"paired": paired,
			})
		}
		Request::History => {
			let core = lock(state)?.core()?;
			Value::Array(core.history()?.into_iter().map(row).collect())
		}
		Request::Text { id, password } => {
			// Released first: opening a locked entry is deliberately slow.
			let core = lock(state)?.core()?;
			Value::String(core.unlock_text(id, &password)?)
		}
		Request::Capture { text } => {
			if text.is_empty() {
				bail!("The clipboard has no text.");
			}
			if text.len() > MAX_TEXT_BYTES {
				bail!("Copied text is too large for history.");
			}
			lock(state)?.core()?.capture(text)?;
			Value::Null
		}
		Request::Delete { id } => {
			lock(state)?.core()?.delete(id)?;
			Value::Null
		}
		Request::Rename { id, name } => {
			lock(state)?.core()?.rename(id, &name)?;
			Value::Null
		}
		Request::Lock { id, password } => {
			require_new_password(&password)?;
			// Released first: deriving the key is deliberately slow.
			let core = lock(state)?.core()?;
			core.lock_entry(id, &password)?;
			Value::Null
		}
		Request::PairingCode { password, create } => pairing_code(state, password, create)?,
		Request::Close => {
			lock(state)?.close()?;
			Value::Null
		}
	})
}

fn decode(credential: &str) -> Result<Pairing> {
	// Not quoted in the error: the credential holds the device token.
	serde_json::from_str(credential).map_err(|_| anyhow::anyhow!("the saved credential is damaged"))
}

fn trimmed(mut device_name: String) -> String {
	device_name.retain(|character| !character.is_control());
	while device_name.len() > MAX_DEVICE_NAME_BYTES {
		device_name.pop();
	}
	device_name
}

fn require_new_password(password: &str) -> Result<()> {
	if !acceptable_new_password(password) {
		bail!("Use a password of at least {MIN_PASSWORD_CHARS} characters.");
	}
	Ok(())
}

fn create_password(server: &ServerAddress, password: &str) -> Result<AdminSession> {
	require_new_password(password)?;
	Ok(server
		.create_master_password(password)?
		.ok_or(PasswordTaken)?)
}

fn pair(
	server: &ServerAddress,
	method: Method,
	secret: &str,
	device_name: String,
) -> Result<(Pairing, Option<AdminSession>)> {
	let admin = match method {
		Method::Code => return Ok((server.pair(secret.trim().into(), device_name)?, None)),
		Method::Password => server.log_in(secret)?,
		Method::NewPassword => create_password(server, secret)?,
	};
	let pairing = server.pair(admin.pairing_code()?.code, device_name)?;
	Ok((pairing, Some(admin)))
}

fn pairing_code(state: &Mutex<State>, password: Option<String>, create: bool) -> Result<Value> {
	let (core, saved) = {
		let state = lock(state)?;
		(state.core()?, state.admin.clone())
	};
	let admin = match password {
		Some(password) if create => create_password(&core.server_address()?, &password)?,
		Some(password) => core.server_address()?.log_in(&password)?,
		None => saved.ok_or(SignInNeeded)?,
	};
	match admin.pairing_code() {
		Ok(issued) => {
			lock(state)?.admin = Some(admin);
			Ok(json!({ "code": issued.code, "expires_in": issued.expires_in.as_secs() }))
		}
		Err(error) if error.downcast_ref() == Some(&ServerError::SessionExpired) => {
			lock(state)?.admin = None;
			Err(SignInNeeded.into())
		}
		Err(error) => Err(error),
	}
}

fn describe(status: SyncStatus) -> (&'static str, Option<String>) {
	match status {
		SyncStatus::Connecting => ("connecting", None),
		SyncStatus::Replaying => ("replaying", None),
		SyncStatus::Ready => ("ready", None),
		SyncStatus::Retrying { reason } => ("offline", Some(reason)),
		SyncStatus::Unauthorized => ("unauthorized", None),
		SyncStatus::StreamChanged => ("stream_changed", None),
		SyncStatus::Failed { reason } => ("failed", Some(reason)),
		SyncStatus::Stopped => ("stopped", None),
	}
}

/// A list row. The full text stays here until it is asked for.
fn row(clip: Clip) -> Value {
	json!({
		"id": clip.id,
		"name": clip.name,
		"preview": clip.content.text().map(|text| excerpt(text, PREVIEW_CHARS)),
		"added_at": clip.added_at,
		"device": clip.device,
		"local": clip.local,
	})
}
