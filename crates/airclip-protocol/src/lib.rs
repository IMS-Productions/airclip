use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = MAX_TEXT_BYTES * 6 + 4096;
pub const REPLAY_BATCH: usize = 128;
pub const MAX_DEVICE_NAME_BYTES: usize = 128;
pub const MAX_NAME_BYTES: usize = 480;
pub const SEAL_SALT_BYTES: usize = 16;
pub const SEAL_NONCE_BYTES: usize = 24;
pub const SEAL_TAG_BYTES: usize = 16;
pub const DEFAULT_PORT: u16 = 8080;
pub const ADMIN_PAIRING_CODE_SECONDS: u64 = 120;
pub const PAIRING_CODE_DIGITS: usize = 6;
pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_PASSWORD_BYTES: usize = 1024;

/// Sent with the `/sync` upgrade. It names the change log that cursors refer to.
pub const STREAM_HEADER: &str = "x-airclip-stream";

pub const SETUP_PATH: &str = "setup";
pub const ADMIN_PASSWORD_PATH: &str = "admin/password";
pub const ADMIN_SESSION_PATH: &str = "admin/session";
pub const ADMIN_PAIRING_CODE_PATH: &str = "admin/pairing-code";

#[derive(Serialize, Deserialize)]
pub struct SetupState {
	pub master_password_set: bool,
}

#[derive(Serialize, Deserialize)]
pub struct PasswordRequest {
	pub password: String,
}

#[derive(Serialize, Deserialize)]
pub struct AdminSessionResponse {
	pub token: String,
}

#[derive(Serialize, Deserialize)]
pub struct PairingCodeResponse {
	pub code: String,
	pub expires_in_seconds: u64,
}

pub fn acceptable_new_password(password: &str) -> bool {
	password.chars().count() >= MIN_PASSWORD_CHARS && password.len() <= MAX_PASSWORD_BYTES
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Mutation {
	pub id: Uuid,
	pub operation: Operation,
}

/// Text encrypted under an entry's password, as hex. Only clients can open it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sealed {
	pub salt: String,
	pub nonce: String,
	pub data: String,
}

impl Sealed {
	pub fn valid(&self) -> bool {
		self.salt.len() == SEAL_SALT_BYTES * 2
			&& self.nonce.len() == SEAL_NONCE_BYTES * 2
			&& self.data.len() >= SEAL_TAG_BYTES * 2
			&& self.data.len() <= (MAX_TEXT_BYTES + SEAL_TAG_BYTES) * 2
			&& self.data.len().is_multiple_of(2)
			&& [&self.salt, &self.nonce, &self.data]
				.into_iter()
				.all(|value| value.bytes().all(|byte| byte.is_ascii_hexdigit()))
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Content {
	Text(String),
	Sealed(Sealed),
}

impl Content {
	/// `None` while the entry is locked.
	pub fn text(&self) -> Option<&str> {
		match self {
			Self::Text(text) => Some(text),
			Self::Sealed(_) => None,
		}
	}

	fn valid(&self) -> bool {
		match self {
			Self::Text(text) => text.len() <= MAX_TEXT_BYTES,
			Self::Sealed(sealed) => sealed.valid(),
		}
	}
}

/// An empty name removes the name.
pub fn acceptable_name(name: &str) -> bool {
	name.len() <= MAX_NAME_BYTES && !name.chars().any(char::is_control)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Operation {
	Add {
		clip_id: Uuid,
		#[serde(flatten)]
		content: Content,
		/// Unix seconds on the capturing device. Entries from older versions have none.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		added_at: Option<u64>,
	},
	Rename {
		clip_id: Uuid,
		name: String,
	},
	/// Replaces the entry's text everywhere, including the server's log of its addition.
	Lock {
		clip_id: Uuid,
		sealed: Sealed,
	},
	Delete {
		clip_id: Uuid,
	},
}

impl Operation {
	/// An unlocked addition with no timestamp.
	pub fn add(clip_id: Uuid, text: impl Into<String>) -> Self {
		Self::Add {
			clip_id,
			content: Content::Text(text.into()),
			added_at: None,
		}
	}

	pub fn clip_id(&self) -> Uuid {
		match self {
			Self::Add { clip_id, .. }
			| Self::Rename { clip_id, .. }
			| Self::Lock { clip_id, .. }
			| Self::Delete { clip_id } => *clip_id,
		}
	}

	pub fn kind(&self) -> &'static str {
		match self {
			Self::Add { .. } => "add",
			Self::Rename { .. } => "rename",
			Self::Lock { .. } => "lock",
			Self::Delete { .. } => "delete",
		}
	}
}

impl Mutation {
	pub fn valid(&self) -> bool {
		match &self.operation {
			Operation::Add { content, .. } => content.valid(),
			Operation::Rename { name, .. } => acceptable_name(name),
			Operation::Lock { sealed, .. } => sealed.valid(),
			Operation::Delete { .. } => true,
		}
	}

	/// Locking rewrites an addition's text, so a retry of it can no longer match exactly.
	pub fn is_locked_retry_of(&self, stored: &Self) -> bool {
		let (
			Operation::Add {
				clip_id, content, ..
			},
			Operation::Add {
				clip_id: stored_clip,
				content: stored_content,
				..
			},
		) = (&self.operation, &stored.operation)
		else {
			return false;
		};
		self.id == stored.id
			&& clip_id == stored_clip
			&& (content.text().is_none() || stored_content.text().is_none())
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
	pub sequence: u64,
	pub mutation: Mutation,
	/// Name of the device that uploaded the mutation, filled in by the server.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub device: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
	Resume { after: u64 },
	Mutate { mutation: Mutation },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
	Change {
		change: Change,
	},
	Ack {
		mutation_id: Uuid,
	},
	Ready {
		through: u64,
	},
	/// Sent only to connections that are open when the pairing happens, never replayed.
	DevicePaired {
		device_name: String,
	},
	Error {
		code: SyncError,
		mutation_id: Option<Uuid>,
	},
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SyncError {
	Unauthorized,
	Temporary,
	InvalidMutation,
	MutationIdConflict,
	ClipIdConflict,
	InvalidCursor,
	InvalidRequest,
}

impl SyncError {
	pub fn rejects_mutation(self) -> bool {
		matches!(
			self,
			Self::InvalidMutation | Self::MutationIdConflict | Self::ClipIdConflict
		)
	}
}

impl std::fmt::Display for SyncError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		write!(formatter, "{self:?}")
	}
}

impl std::error::Error for SyncError {}

#[derive(Serialize, Deserialize)]
pub struct PairRequest {
	pub code: String,
	pub device_name: String,
}

#[derive(Serialize, Deserialize)]
pub struct PairResponse {
	pub device_id: Uuid,
	pub token: String,
}
