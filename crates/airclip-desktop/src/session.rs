//! Setup, pairing and sync status logic. Nothing here touches the UI.

use airclip_core::{
	AdminSession, Changes, Core, NotPaired, Pairing, ServerAddress, ServerError, SyncHandle,
	SyncStatus,
};
use airclip_protocol::{MAX_DEVICE_NAME_BYTES, MIN_PASSWORD_CHARS, acceptable_new_password};
use anyhow::{Context, Result, bail};
use std::{
	path::{Path, PathBuf},
	time::Instant,
};

const CA_FILE_VARIABLE: &str = "AIRCLIP_CA_FILE";
const PAUSED_SETTING: &str = "history_paused";

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn data_directory() -> Result<PathBuf> {
	airclip_core::application_directory()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn data_directory() -> Result<PathBuf> {
	let variable = |name| std::env::var_os(name).map(PathBuf::from);
	variable("AIRCLIP_DATA_DIR")
		.or_else(|| variable("XDG_DATA_HOME").map(|path| path.join("airclip")))
		.or_else(|| variable("HOME").map(|path| path.join(".local/share/airclip")))
		.context("find a directory for AirClip data")
}

/// Returns `None` until this device has been paired.
pub fn open_saved(directory: &Path) -> Result<Option<Core>> {
	match Core::open(directory, None) {
		Ok(core) => Ok(Some(core)),
		Err(error) if error.is::<NotPaired>() => Ok(None),
		Err(error) => Err(error),
	}
}

pub fn history_paused(core: &Core) -> Result<bool> {
	Ok(core.settings()?[PAUSED_SETTING].as_bool().unwrap_or(false))
}

pub fn set_history_paused(core: &Core, paused: bool) -> Result<()> {
	let mut settings = core.settings()?;
	if !settings.is_object() {
		settings = serde_json::json!({});
	}
	settings[PAUSED_SETTING] = paused.into();
	core.set_settings(settings)
}

pub fn server_from_input(host: &str, port: &str) -> Result<ServerAddress> {
	let Ok(port) = port.trim().parse::<u16>() else {
		bail!("Enter a port from 1 to 65535.");
	};
	let trusted_ca = std::env::var_os(CA_FILE_VARIABLE)
		.map(|path| std::fs::read_to_string(path).context("Could not read AIRCLIP_CA_FILE."))
		.transpose()?;
	ServerAddress::new(host, port, trusted_ca)
}

pub fn check_new_password(password: &str, confirmation: &str) -> Result<(), (usize, String)> {
	if !acceptable_new_password(password) {
		Err((
			0,
			format!("Use a password of at least {MIN_PASSWORD_CHARS} characters."),
		))
	} else if password != confirmation {
		Err((1, "The passwords do not match.".into()))
	} else {
		Ok(())
	}
}

fn device_name() -> String {
	let mut name = ["COMPUTERNAME", "HOSTNAME"]
		.iter()
		.find_map(|variable| std::env::var(variable).ok())
		.filter(|name| !name.trim().is_empty())
		.unwrap_or_else(|| "AirClip desktop".into());
	name.retain(|character| !character.is_control());
	while name.len() > MAX_DEVICE_NAME_BYTES {
		name.pop();
	}
	name
}

pub fn pair_with_code(server: &ServerAddress, code: &str) -> Result<Pairing> {
	server.pair(code.trim().into(), device_name())
}

/// An administrator pairs this device through the same one-time code flow as any other.
pub fn pair_as_admin(admin: &AdminSession) -> Result<Pairing> {
	pair_with_code(admin.server(), &admin.pairing_code()?.code)
}

/// Returns `None` if someone else configured the server first.
pub fn create_password(server: &ServerAddress, password: &str) -> Result<Option<AdminSession>> {
	match server.set_master_password(password) {
		Ok(admin) => Ok(Some(admin)),
		// A retry after a lost response finds our own password already in place.
		Err(error) if error.downcast_ref() == Some(&ServerError::AlreadySetUp) => {
			match server.log_in(password) {
				Ok(admin) => Ok(Some(admin)),
				Err(error) if error.downcast_ref() == Some(&ServerError::WrongPassword) => Ok(None),
				Err(error) => Err(error),
			}
		}
		Err(error) => Err(error),
	}
}

/// Replaces this device's credential on the same server. Sync must be stopped.
pub fn repair_with_code(core: &Core, code: &str) -> Result<()> {
	core.repair(code.trim().into(), device_name())
}

pub fn repair_as_admin(core: &Core, admin: &AdminSession) -> Result<()> {
	repair_with_code(core, &admin.pairing_code()?.code)
}

/// The running sync worker.
pub struct Syncing {
	core: Core,
	handle: Option<SyncHandle>,
	/// Pairing again vouches for the server, so a replaced one is accepted until sync is ready.
	just_paired: bool,
}

impl Syncing {
	pub fn start(core: &Core) -> Result<Self> {
		Ok(Self {
			core: core.clone(),
			handle: Some(core.start_sync()?),
			just_paired: false,
		})
	}

	pub fn after_pairing(core: &Core) -> Result<Self> {
		let mut syncing = Self::start(core)?;
		syncing.just_paired = true;
		Ok(syncing)
	}

	pub fn poll(&mut self) -> Result<SyncStatus> {
		let Some(handle) = &self.handle else {
			return Ok(SyncStatus::Stopped);
		};
		let status = handle.status();
		if self.just_paired && status == SyncStatus::StreamChanged {
			self.just_paired = false;
			// The worker has to finish before the core lets go of the old stream.
			self.stop()?;
			self.core.accept_new_stream()?;
			self.handle = Some(self.core.start_sync()?);
			return Ok(SyncStatus::Connecting);
		}
		if status == SyncStatus::Ready {
			self.just_paired = false;
		}
		Ok(status)
	}

	pub fn take_paired_devices(&self) -> Vec<String> {
		self.handle
			.as_ref()
			.map(SyncHandle::take_paired_devices)
			.unwrap_or_default()
	}

	pub fn take_changes(&self) -> Changes {
		self.handle
			.as_ref()
			.map(SyncHandle::take_changes)
			.unwrap_or_default()
	}

	/// Waits for the worker, which is quick once sync has given up.
	pub fn stop(&mut self) -> Result<()> {
		self.handle.take().map_or(Ok(()), SyncHandle::shutdown)
	}
}

pub struct IssuedCode {
	pub admin: AdminSession,
	pub code: String,
	pub lifetime_seconds: u64,
	/// Measured from before the request, so it is never later than the server's deadline.
	pub expires_at: Instant,
}

pub fn issue_code(admin: AdminSession) -> Result<IssuedCode> {
	let requested = Instant::now();
	let issued = admin.pairing_code()?;
	Ok(IssuedCode {
		admin,
		code: issued.code,
		lifetime_seconds: issued.expires_in.as_secs(),
		expires_at: requested + issued.expires_in,
	})
}

pub fn is_error(error: &anyhow::Error, expected: ServerError) -> bool {
	error.downcast_ref::<ServerError>() == Some(&expected)
}

/// What the main window shows for each stage of the connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
	Connecting,
	Connected,
	Disconnected,
	Unauthorized,
	ServerReplaced,
	Failed,
	Stopped,
}

impl Connection {
	/// Reconnect attempts stay "disconnected" until they succeed, so they are not re-announced.
	pub fn next(self, status: &SyncStatus) -> Self {
		match status {
			SyncStatus::Ready => Self::Connected,
			SyncStatus::Retrying { .. } => Self::Disconnected,
			SyncStatus::Unauthorized => Self::Unauthorized,
			SyncStatus::StreamChanged => Self::ServerReplaced,
			SyncStatus::Failed { .. } => Self::Failed,
			SyncStatus::Stopped => Self::Stopped,
			SyncStatus::Connecting | SyncStatus::Replaying => match self {
				Self::Disconnected => Self::Disconnected,
				_ => Self::Connecting,
			},
		}
	}

	/// Whether sync has stopped for a reason that pairing again fixes.
	pub fn needs_pairing(self) -> bool {
		matches!(self, Self::Unauthorized | Self::ServerReplaced)
	}

	pub fn describe(self) -> &'static str {
		match self {
			Self::Connecting => "Connecting to the server.",
			Self::Connected => "Connected and synced.",
			Self::Disconnected => {
				"Disconnected. Retrying. Check that the server is running and reachable."
			}
			Self::Unauthorized => {
				"This device is no longer authorized. The server may have revoked it or been reset. To reconnect, choose Server, then Pair again."
			}
			Self::ServerReplaced => {
				"The server's history was replaced, so sync stopped. History on this device is unchanged. To reconnect, choose Server, then Pair again."
			}
			Self::Failed => "Sync stopped because of an error. Restart AirClip to try again.",
			Self::Stopped => "Sync is stopped.",
		}
	}

	pub fn worth_announcing(self) -> bool {
		!matches!(self, Self::Connecting)
	}
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
