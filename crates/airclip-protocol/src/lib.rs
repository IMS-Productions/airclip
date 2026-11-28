use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
pub const MAX_FRAME_BYTES: usize = MAX_TEXT_BYTES * 6 + 4096;
pub const REPLAY_BATCH: usize = 128;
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

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Operation {
	Add { clip_id: Uuid, text: String },
	Delete { clip_id: Uuid },
}

impl Mutation {
	pub fn valid(&self) -> bool {
		match &self.operation {
			Operation::Add { text, .. } => text.len() <= MAX_TEXT_BYTES,
			Operation::Delete { .. } => true,
		}
	}
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Change {
	pub sequence: u64,
	pub mutation: Mutation,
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
