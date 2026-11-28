mod admin;
pub mod json;
mod storage;
mod sync;

pub use admin::{AdminSession, PairingCode, ServerAddress, ServerError};
use airclip_protocol::{Change, Mutation, Operation, SyncError};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
	path::Path,
	sync::{Arc, Mutex, MutexGuard, TryLockError},
};
pub use storage::NotPaired;
pub use sync::{SyncHandle, SyncStatus};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Pairing {
	pub server_url: String,
	pub device_id: Uuid,
	pub device_token: String,
	#[serde(default)]
	pub trusted_ca_pem: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
	pub settings: serde_json::Value,
}

impl Default for Preferences {
	fn default() -> Self {
		Self {
			settings: serde_json::json!({}),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
	pub id: Uuid,
	pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RejectedMutation {
	pub mutation_id: Uuid,
	pub clip_id: Uuid,
	pub reason: SyncError,
}

/// An opaque marker the platform adapter stores alongside AirClip's clipboard write.
#[derive(Clone, Serialize, Deserialize)]
pub struct ClipboardWrite {
	owner: Uuid,
	serial: u64,
}

#[derive(Default)]
pub struct ClipboardEvent {
	pub write: Option<ClipboardWrite>,
	/// The adapter normalizes revisions to monotonically increasing values for this process.
	pub revision: Option<u64>,
}

struct Local {
	db: Connection,
	_directory_lock: std::fs::File,
	preferences: Preferences,
	clipboard_owner: Uuid,
	clipboard_serial: u64,
	observed_revision: Option<u64>,
	own_revision: Option<u64>,
}

#[derive(Clone)]
pub struct Core {
	local: Arc<Mutex<Local>>,
	preferences_file: Arc<json::JsonFile>,
	sync_active: Arc<std::sync::atomic::AtomicBool>,
	wake: Arc<tokio::sync::Notify>,
	clipboard_gate: Arc<Mutex<()>>,
}

fn create_directory(directory: &Path) -> Result<()> {
	let mut builder = std::fs::DirBuilder::new();
	builder.recursive(true);
	#[cfg(unix)]
	{
		use std::os::unix::fs::DirBuilderExt;
		builder.mode(0o700);
	}
	builder.create(directory).context("create client directory")
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn application_directory() -> Result<std::path::PathBuf> {
	let directory = homeport::Homeport::new("airclip")
		.with_config_override("AIRCLIP_DATA_DIR")
		.config_dir();
	create_directory(&directory)?;
	Ok(directory)
}

impl Core {
	/// Clone the returned handle; each directory can be opened by one core at a time.
	pub fn open(directory: impl AsRef<Path>, initial: Option<Pairing>) -> Result<Self> {
		create_directory(directory.as_ref())?;
		let directory_lock = std::fs::OpenOptions::new()
			.read(true)
			.write(true)
			.create(true)
			.truncate(false)
			.open(directory.as_ref().join("client.lock"))
			.context("open client directory lock")?;
		directory_lock
			.try_lock()
			.context("client directory is already open")?;
		let mut db = Connection::open(directory.as_ref().join("history.sqlite"))
			.context("open client database")?;
		db.busy_timeout(std::time::Duration::from_secs(5))?;
		db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
		let preferences_file = Arc::new(json::JsonFile::new(directory.as_ref().join("state.json")));
		let preferences = storage::initialize(&mut db, &preferences_file, initial)?;
		Ok(Self {
			local: Arc::new(Mutex::new(Local {
				db,
				_directory_lock: directory_lock,
				preferences,
				clipboard_owner: Uuid::new_v4(),
				clipboard_serial: 0,
				observed_revision: None,
				own_revision: None,
			})),
			preferences_file,
			sync_active: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			wake: Arc::new(tokio::sync::Notify::new()),
			clipboard_gate: Arc::new(Mutex::new(())),
		})
	}

	fn lock(&self) -> Result<MutexGuard<'_, Local>> {
		self.local
			.lock()
			.map_err(|_| anyhow::anyhow!("client state lock poisoned"))
	}

	fn pairing(&self) -> Result<Pairing> {
		storage::pairing(&self.lock()?.db)
	}
	pub fn server_address(&self) -> Result<ServerAddress> {
		let pairing = self.pairing()?;
		ServerAddress::from_url(&pairing.server_url, pairing.trusted_ca_pem)
	}
	pub fn device_id(&self) -> Result<Uuid> {
		Ok(self.pairing()?.device_id)
	}
	pub fn cursor(&self) -> Result<u64> {
		storage::cursor(&self.lock()?.db)
	}
	pub fn settings(&self) -> Result<serde_json::Value> {
		Ok(self.lock()?.preferences.settings.clone())
	}

	pub fn set_settings(&self, settings: serde_json::Value) -> Result<()> {
		let mut local = self.lock()?;
		let preferences = Preferences { settings };
		self.preferences_file
			.write(&preferences)
			.context("save preferences")?;
		local.preferences = preferences;
		Ok(())
	}

	/// Stop the worker before explicitly pairing again. The existing origin and CA are retained.
	pub fn repair(&self, code: String, device_name: String) -> Result<()> {
		let _slot = sync::SyncSlot::acquire(self.sync_active.clone())?;
		let previous = self.pairing()?;
		let replacement = pair(
			&previous.server_url,
			code,
			device_name,
			previous.trusted_ca_pem,
		)?;
		storage::replace_pairing(&mut self.lock()?.db, &replacement)
	}

	/// Recovery for `SyncStatus::StreamChanged`. Stop the worker first. The next sync replays the
	/// server's stream from the start; local history and unsent work are kept.
	pub fn accept_new_stream(&self) -> Result<()> {
		let _slot = sync::SyncSlot::acquire(self.sync_active.clone())?;
		storage::reset_stream(&mut self.lock()?.db)
	}

	/// Unmarked observations are always treated as user copies, even when their text matches a restore.
	pub fn capture(&self, text: String) -> Result<Option<Uuid>> {
		self.observe(text, ClipboardEvent::default())
	}

	fn clipboard_guard(&self) -> Result<MutexGuard<'_, ()>> {
		match self.clipboard_gate.try_lock() {
			Ok(guard) => Ok(guard),
			Err(TryLockError::WouldBlock) => bail!(
				"clipboard adapter must serialize writes and defer observations until copy_to returns"
			),
			Err(TryLockError::Poisoned(_)) => bail!("clipboard adapter lock poisoned"),
		}
	}

	/// Drain older observations before a restore; defer reentrant notifications until it returns.
	pub fn observe(&self, text: String, event: ClipboardEvent) -> Result<Option<Uuid>> {
		let _clipboard = self.clipboard_guard()?;
		let mut local = self.lock()?;
		let mut own = false;
		if let Some(revision) = event.revision {
			if local
				.observed_revision
				.is_some_and(|observed| revision <= observed)
			{
				return Ok(None);
			}
			own = local.own_revision == Some(revision);
		} else if event.write.is_some_and(|write| {
			write.owner == local.clipboard_owner
				&& write.serial > 0
				&& write.serial <= local.clipboard_serial
		}) {
			return Ok(None);
		}
		let clip_id = if own {
			None
		} else {
			let id = Uuid::new_v4();
			queue(
				&mut local.db,
				&Mutation {
					id: Uuid::new_v4(),
					operation: Operation::Add { clip_id: id, text },
				},
			)?;
			Some(id)
		};
		if let Some(revision) = event.revision {
			local.observed_revision = Some(revision);
		}
		drop(local);
		if clip_id.is_some() {
			self.wake.notify_one();
		}
		Ok(clip_id)
	}

	pub fn delete(&self, clip_id: Uuid) -> Result<()> {
		queue(
			&mut self.lock()?.db,
			&Mutation {
				id: Uuid::new_v4(),
				operation: Operation::Delete { clip_id },
			},
		)?;
		self.wake.notify_one();
		Ok(())
	}

	/// The adapter returns the new revision before delivering notifications for this write.
	pub fn copy_to(
		&self,
		clip_id: Uuid,
		write: impl FnOnce(&str, ClipboardWrite) -> Result<Option<u64>>,
	) -> Result<()> {
		let _clipboard = self.clipboard_guard()?;
		let (text, marker) = {
			let mut local = self.lock()?;
			let text: String = local
				.db
				.query_row(
					"SELECT text FROM visible_history WHERE id=?",
					[clip_id.to_string()],
					|row| row.get(0),
				)
				.context("find clipboard entry")?;
			if let Some(previous) = local.own_revision.take() {
				local.observed_revision = Some(
					local
						.observed_revision
						.map_or(previous, |observed| observed.max(previous)),
				);
			}
			local.clipboard_serial = local
				.clipboard_serial
				.checked_add(1)
				.context("clipboard write counter exhausted")?;
			(
				text,
				ClipboardWrite {
					owner: local.clipboard_owner,
					serial: local.clipboard_serial,
				},
			)
		};
		if let Some(revision) = write(&text, marker).context("write local clipboard")? {
			let mut local = self.lock()?;
			if local
				.observed_revision
				.is_some_and(|observed| revision <= observed)
			{
				bail!("clipboard adapter returned a revision that did not advance");
			}
			local.own_revision = Some(revision);
		}
		Ok(())
	}

	/// Changes whenever stored data does, so a host can poll cheaply before rereading `history()`.
	/// Only comparable within one open core.
	pub fn revision(&self) -> Result<u64> {
		Ok(self.lock()?.db.total_changes())
	}

	pub fn history(&self) -> Result<Vec<Clip>> {
		let local = self.lock()?;
		let mut statement = local.db.prepare("SELECT id,text FROM visible_history ORDER BY (sequence IS NULL) DESC,COALESCE(sequence,position) DESC,id")?;
		let rows =
			statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
		rows.map(|row| {
			let (id, text) = row?;
			Ok(Clip {
				id: Uuid::parse_str(&id)?,
				text,
			})
		})
		.collect()
	}

	/// Includes quarantined rejections, which remain stored until explicitly retried or recovered.
	pub fn pending_count(&self) -> Result<usize> {
		let count: i64 = self
			.lock()?
			.db
			.query_row("SELECT COUNT(*) FROM outbox", [], |r| r.get(0))?;
		usize::try_from(count).context("outbox count exceeds platform limits")
	}

	pub fn rejections(&self) -> Result<Vec<RejectedMutation>> {
		let local = self.lock()?;
		let mut statement = local.db.prepare(
			"SELECT id,clip_id,rejection FROM outbox WHERE rejection IS NOT NULL ORDER BY position",
		)?;
		let rows = statement.query_map([], |r| {
			Ok((
				r.get::<_, String>(0)?,
				r.get::<_, String>(1)?,
				r.get::<_, String>(2)?,
			))
		})?;
		rows.map(|row| {
			let (mutation_id, clip_id, reason) = row?;
			Ok(RejectedMutation {
				mutation_id: Uuid::parse_str(&mutation_id)?,
				clip_id: Uuid::parse_str(&clip_id)?,
				reason: serde_json::from_str(&reason)?,
			})
		})
		.collect()
	}

	pub fn retry_rejected(&self, mutation_id: Uuid) -> Result<()> {
		if self.lock()?.db.execute(
			"UPDATE outbox SET rejection=NULL WHERE id=? AND rejection IS NOT NULL",
			[mutation_id.to_string()],
		)? != 1
		{
			bail!("rejected mutation {mutation_id} does not exist");
		}
		self.wake.notify_one();
		Ok(())
	}

	/// Discard rejected work. Discarding an add also cancels its dependent queued deletes, and
	/// returns the new local-only ID of its text if the server does not hold that text.
	pub fn discard_rejected(&self, mutation_id: Uuid) -> Result<Option<Uuid>> {
		let mut local = self.lock()?;
		let tx = local.db.transaction()?;
		let position: i64 = tx
			.query_row(
				"SELECT position FROM outbox WHERE id=? AND rejection IS NOT NULL",
				[mutation_id.to_string()],
				|row| row.get(0),
			)
			.with_context(|| format!("find rejected mutation {mutation_id}"))?;
		let recovered = match outbox_mutation(&tx, mutation_id)?.operation {
			Operation::Add { clip_id, text } => {
				tx.execute(
					"DELETE FROM outbox WHERE position>? AND kind='delete' AND clip_id=?",
					params![position, clip_id.to_string()],
				)?;
				keep_unsent_text(&tx, clip_id, text)?
			}
			Operation::Delete { .. } => None,
		};
		tx.execute("DELETE FROM outbox WHERE id=?", [mutation_id.to_string()])?;
		tx.commit()
			.context("discard rejected mutation and dependent deletes")?;
		drop(local);
		self.wake.notify_one();
		Ok(recovered)
	}

	fn pending(&self) -> Result<Option<Mutation>> {
		let payload: Option<String> = self
			.lock()?
			.db
			.query_row(
				"SELECT q.payload FROM outbox q WHERE q.rejection IS NULL AND NOT EXISTS(
				SELECT 1 FROM outbox blocked WHERE blocked.position<q.position
				AND blocked.clip_id=q.clip_id AND blocked.kind='add' AND blocked.rejection IS NOT NULL)
				ORDER BY q.position LIMIT 1",
				[],
				|r| r.get(0),
			)
			.optional()?;
		payload
			.map(|payload| serde_json::from_str(&payload).context("decode outbox mutation"))
			.transpose()
	}

	fn reject(&self, id: Uuid, reason: SyncError) -> Result<()> {
		self.lock()?
			.db
			.execute(
				"UPDATE outbox SET rejection=? WHERE id=?",
				params![serde_json::to_string(&reason)?, id.to_string()],
			)
			.context("quarantine rejected mutation")?;
		Ok(())
	}

	fn acknowledge(&self, id: Uuid) -> Result<()> {
		let mut local = self.lock()?;
		let tx = local.db.transaction()?;
		let mutation = outbox_mutation(&tx, id)?;
		if matches!(mutation.operation, Operation::Delete { .. }) {
			apply(&tx, &mutation, None)?;
		}
		tx.execute("DELETE FROM outbox WHERE id=?", [id.to_string()])?;
		tx.commit().context("commit upload acknowledgment")
	}

	fn receive(&self, change: Change) -> Result<bool> {
		if !change.mutation.valid() {
			bail!("incoming text exceeds size limit");
		}
		let mut local = self.lock()?;
		let cursor = storage::cursor(&local.db)?;
		if change.sequence <= cursor {
			return Ok(false);
		}
		if cursor.checked_add(1) != Some(change.sequence) {
			return Err(anyhow::Error::new(SyncError::InvalidCursor)
				.context(format!("server sequence gap after {cursor}")));
		}
		let tx = local.db.transaction()?;
		apply(&tx, &change.mutation, Some(change.sequence))?;
		tx.execute(
			"UPDATE sync_state SET cursor=? WHERE id=1",
			[i64::try_from(change.sequence)?],
		)?;
		tx.commit().context("commit incoming history and cursor")?;
		Ok(true)
	}
}

fn queue(db: &mut Connection, mutation: &Mutation) -> Result<()> {
	if !mutation.valid() {
		bail!("text exceeds 1 MiB limit");
	}
	let tx = db.transaction()?;
	if matches!(mutation.operation, Operation::Add { .. }) {
		apply(&tx, mutation, None)?;
	}
	let (kind, clip_id) = match &mutation.operation {
		Operation::Add { clip_id, .. } => ("add", clip_id),
		Operation::Delete { clip_id } => ("delete", clip_id),
	};
	tx.execute(
		"INSERT INTO outbox(id,payload,kind,clip_id) VALUES(?,?,?,?)",
		params![
			mutation.id.to_string(),
			serde_json::to_string(mutation)?,
			kind,
			clip_id.to_string()
		],
	)?;
	tx.commit().context("commit local history and outbox")
}

fn outbox_mutation(tx: &Transaction<'_>, id: Uuid) -> Result<Mutation> {
	let payload: String = tx
		.query_row(
			"SELECT payload FROM outbox WHERE id=?",
			[id.to_string()],
			|row| row.get(0),
		)
		.with_context(|| format!("read queued mutation {id}"))?;
	serde_json::from_str(&payload).with_context(|| format!("decode queued mutation {id}"))
}

/// A `sequence` marks the server's copy, which replaces an optimistic one. Tombstones always win.
fn apply(tx: &Transaction<'_>, mutation: &Mutation, sequence: Option<u64>) -> Result<()> {
	match &mutation.operation {
		Operation::Add { clip_id, text } => {
			let sequence = sequence
				.map(i64::try_from)
				.transpose()
				.context("sequence exceeds SQLite limits")?;
			tx.execute(
				"INSERT INTO history(id,text,deleted,position,sequence)
				VALUES(?,?,0,(SELECT COALESCE(MAX(position),0)+1 FROM history),?)
				ON CONFLICT(id) DO UPDATE SET text=excluded.text,sequence=excluded.sequence
				WHERE history.deleted=0 AND excluded.sequence IS NOT NULL",
				params![clip_id.to_string(), text, sequence],
			)?;
		}
		Operation::Delete { clip_id } => {
			tx.execute("INSERT INTO history(id,text,deleted,position) VALUES(?,NULL,1,0) ON CONFLICT(id) DO UPDATE SET text=NULL,deleted=1", [clip_id.to_string()])?;
		}
	}
	Ok(())
}

/// Moves a rejected add's text away from an ID that the server may use for something else.
fn keep_unsent_text(tx: &Transaction<'_>, clip_id: Uuid, text: String) -> Result<Option<Uuid>> {
	let held_by_server: bool = tx.query_row(
		"SELECT EXISTS(SELECT 1 FROM history WHERE id=? AND text=? AND sequence IS NOT NULL)",
		params![clip_id.to_string(), text],
		|row| row.get(0),
	)?;
	if held_by_server {
		return Ok(None);
	}
	let recovered = Uuid::new_v4();
	let moved = tx.execute(
		"UPDATE history SET id=? WHERE id=? AND deleted=0 AND sequence IS NULL",
		params![recovered.to_string(), clip_id.to_string()],
	)?;
	if moved == 0 {
		let operation = Operation::Add {
			clip_id: recovered,
			text,
		};
		apply(
			tx,
			&Mutation {
				id: Uuid::new_v4(),
				operation,
			},
			None,
		)?;
	}
	Ok(Some(recovered))
}

fn validate_url(server: &str) -> Result<url::Url> {
	let url = url::Url::parse(server).context("parse paired server origin")?;
	if url.scheme() != "https"
		|| url.host_str().is_none()
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.query().is_some()
		|| url.fragment().is_some()
		|| url.path() != "/"
	{
		bail!("server URL must be an HTTPS origin without credentials, query, or fragment");
	}
	Ok(url)
}

/// Pairing is blocking; call from a host worker thread. Certificates are always verified.
pub fn pair(
	server: &str,
	code: String,
	device_name: String,
	trusted_ca_pem: Option<String>,
) -> Result<Pairing> {
	let url = validate_url(server)?;
	let request = admin::client(trusted_ca_pem.as_deref())?
		.post(url.join("pair")?)
		.json(&airclip_protocol::PairRequest { code, device_name });
	let response = admin::send(request)?;
	let status = response.status();
	if !status.is_success() {
		return Err(admin::failure(
			status.as_u16(),
			&[
				(400, ServerError::InvalidPairingCode),
				(413, ServerError::InvalidPairingCode),
			],
		));
	}
	let response: airclip_protocol::PairResponse =
		response.json().context("decode pairing response")?;
	Ok(Pairing {
		server_url: url.to_string(),
		device_id: response.device_id,
		device_token: response.token,
		trusted_ca_pem,
	})
}

#[cfg(test)]
mod tests;
