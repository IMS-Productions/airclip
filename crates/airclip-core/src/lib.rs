mod admin;
pub mod json;
mod seal;
mod storage;
mod sync;

pub use admin::{AdminSession, PairingCode, ServerAddress, ServerError};
pub use airclip_protocol::Content;
use airclip_protocol::{Change, Mutation, Operation, Sealed, SyncError, acceptable_name};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
pub use seal::WrongPassword;
use serde::{Deserialize, Serialize};
use std::{
	path::Path,
	sync::{Arc, Mutex, MutexGuard, TryLockError},
	time::{SystemTime, UNIX_EPOCH},
};
pub use storage::NotPaired;
pub use sync::{Changes, SyncHandle, SyncStatus};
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
	pub content: Content,
	pub name: Option<String>,
	/// Unix seconds. Unknown for entries from older versions.
	pub added_at: Option<u64>,
	/// The server's name for the device that added it. Unknown until the server echoes it.
	pub device: Option<String>,
	/// Added here and not yet echoed by the server.
	pub local: bool,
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
	/// The device token, when the host stores it instead of the database.
	held_token: Option<Arc<str>>,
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
		db.execute_batch(
			"PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;",
		)?;
		let preferences_file = Arc::new(json::JsonFile::new(directory.as_ref().join("state.json")));
		let preferences = storage::initialize(&mut db, &preferences_file, initial)?;
		// Left pending if something else has the database open; the next open or lock retries.
		let _ = storage::scrub(&db);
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
			held_token: None,
		})
	}

	/// For hosts with their own secret storage: the token stays in memory and is never written
	/// here. A new credential for the same server replaces the saved device and keeps history.
	pub fn open_with_credential(directory: impl AsRef<Path>, credential: Pairing) -> Result<Self> {
		let token: Arc<str> = credential.device_token.as_str().into();
		let record = Pairing {
			device_token: String::new(),
			..credential
		};
		let mut core = Self::open(directory, Some(record.clone()))?;
		{
			let mut local = core.lock()?;
			if storage::pairing(&local.db)?.server_url != record.server_url {
				bail!("this history belongs to a different server");
			}
			storage::replace_pairing(&mut local.db, &record)?;
		}
		core.held_token = Some(token);
		Ok(core)
	}

	fn lock(&self) -> Result<MutexGuard<'_, Local>> {
		self.local
			.lock()
			.map_err(|_| anyhow::anyhow!("client state lock poisoned"))
	}

	fn pairing(&self) -> Result<Pairing> {
		let mut pairing = storage::pairing(&self.lock()?.db)?;
		if let Some(token) = &self.held_token {
			pairing.device_token = token.to_string();
		}
		Ok(pairing)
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
		if self.held_token.is_some() {
			bail!("pair again and reopen with the new credential");
		}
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
					operation: Operation::Add {
						clip_id: id,
						content: Content::Text(text),
						added_at: SystemTime::now()
							.duration_since(UNIX_EPOCH)
							.ok()
							.map(|since| since.as_secs()),
					},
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

	/// Gives the entry a name, or removes it when `name` is blank.
	pub fn rename(&self, clip_id: Uuid, name: &str) -> Result<()> {
		let name = name.trim();
		if !acceptable_name(name) {
			bail!("that name is too long or contains control characters");
		}
		let mut local = self.lock()?;
		find(&local.db, clip_id)?;
		queue(
			&mut local.db,
			&Mutation {
				id: Uuid::new_v4(),
				operation: Operation::Rename {
					clip_id,
					name: name.into(),
				},
			},
		)?;
		drop(local);
		self.wake.notify_one();
		Ok(())
	}

	/// Encrypts the entry and erases its plaintext here; sync does the same on the server and on
	/// other devices. Slow by design, so call it off the UI thread. There is no recovery.
	pub fn lock_entry(&self, clip_id: Uuid, password: &str) -> Result<()> {
		if password.is_empty() {
			bail!("a password is required");
		}
		let text = match find(&self.lock()?.db, clip_id)? {
			Content::Text(text) => text,
			Content::Sealed(_) => bail!("that entry is already locked"),
		};
		let sealed = seal::seal(&text, password)?;
		let mut local = self.lock()?;
		// It may have been deleted or locked while the key was being derived.
		if find(&local.db, clip_id)?.text().is_none() {
			bail!("that entry is already locked");
		}
		queue(
			&mut local.db,
			&Mutation {
				id: Uuid::new_v4(),
				operation: Operation::Lock { clip_id, sealed },
			},
		)?;
		let scrubbed = storage::scrub(&local.db);
		drop(local);
		self.wake.notify_one();
		scrubbed.context("the entry is locked, but its old text is not yet erased from disk")
	}

	/// The plaintext of a locked entry, which stays locked. Slow, like `lock_entry`.
	pub fn unlock_text(&self, clip_id: Uuid, password: &str) -> Result<String> {
		match find(&self.lock()?.db, clip_id)? {
			Content::Sealed(sealed) => seal::open(&sealed, password),
			Content::Text(text) => Ok(text),
		}
	}

	/// Copies an unlocked entry. A locked one needs `unlock_text` and then `copy_text`.
	pub fn copy_to(
		&self,
		clip_id: Uuid,
		write: impl FnOnce(&str, ClipboardWrite) -> Result<Option<u64>>,
	) -> Result<()> {
		let content = find(&self.lock()?.db, clip_id)?;
		let text = content.text().context("that entry is locked")?;
		self.copy_text(text, write)
	}

	/// The adapter returns the new revision before delivering notifications for this write.
	pub fn copy_text(
		&self,
		text: &str,
		write: impl FnOnce(&str, ClipboardWrite) -> Result<Option<u64>>,
	) -> Result<()> {
		let _clipboard = self.clipboard_guard()?;
		let marker = {
			let mut local = self.lock()?;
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
			ClipboardWrite {
				owner: local.clipboard_owner,
				serial: local.clipboard_serial,
			}
		};
		if let Some(revision) = write(text, marker).context("write local clipboard")? {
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
		let mut statement = local.db.prepare(
			"SELECT id,text,sealed,name,added_at,device,sequence IS NULL FROM visible_history
			ORDER BY (sequence IS NULL) DESC,COALESCE(sequence,position) DESC,id",
		)?;
		let rows = statement.query_map([], |r| {
			Ok((
				r.get::<_, String>(0)?,
				r.get::<_, Option<String>>(1)?,
				r.get::<_, Option<String>>(2)?,
				r.get::<_, Option<String>>(3)?,
				r.get::<_, Option<i64>>(4)?,
				r.get::<_, Option<String>>(5)?,
				r.get::<_, bool>(6)?,
			))
		})?;
		rows.map(|row| {
			let (id, text, sealed, name, added_at, device, unsequenced) = row?;
			Ok(Clip {
				id: Uuid::parse_str(&id)?,
				content: content(text, sealed)?,
				name,
				added_at: added_at.and_then(|seconds| u64::try_from(seconds).ok()),
				local: unsequenced && device.is_none(),
				device,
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

	/// Discard rejected work. Discarding an add also cancels its dependent queued changes, and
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
			Operation::Add {
				clip_id,
				content,
				added_at,
			} => {
				tx.execute(
					"DELETE FROM outbox WHERE position>? AND kind!='add' AND clip_id=?",
					params![position, clip_id.to_string()],
				)?;
				keep_unsent_text(&tx, clip_id, content, added_at)?
			}
			Operation::Rename { .. } | Operation::Lock { .. } | Operation::Delete { .. } => None,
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

	fn acknowledge(&self, id: Uuid) -> Result<Changes> {
		let mut local = self.lock()?;
		let tx = local.db.transaction()?;
		let mutation = outbox_mutation(&tx, id)?;
		let mut changes = Changes::default();
		if matches!(mutation.operation, Operation::Delete { .. }) {
			changes = news(&tx, &mutation.operation)?;
			apply(&tx, &mutation, None, None)?;
		}
		tx.execute("DELETE FROM outbox WHERE id=?", [id.to_string()])?;
		tx.commit().context("commit upload acknowledgment")?;
		Ok(changes)
	}

	/// Returns `None` for a change already applied.
	fn receive(&self, change: Change) -> Result<Option<Changes>> {
		if !change.mutation.valid() {
			bail!("incoming text exceeds size limit");
		}
		let mut local = self.lock()?;
		let cursor = storage::cursor(&local.db)?;
		if change.sequence <= cursor {
			return Ok(None);
		}
		if cursor.checked_add(1) != Some(change.sequence) {
			return Err(anyhow::Error::new(SyncError::InvalidCursor)
				.context(format!("server sequence gap after {cursor}")));
		}
		let tx = local.db.transaction()?;
		let changes = news(&tx, &change.mutation.operation)?;
		apply(
			&tx,
			&change.mutation,
			Some(change.sequence),
			change.device.as_deref(),
		)?;
		tx.execute(
			"UPDATE sync_state SET cursor=? WHERE id=1",
			[i64::try_from(change.sequence)?],
		)?;
		tx.commit().context("commit incoming history and cursor")?;
		if matches!(change.mutation.operation, Operation::Lock { .. }) {
			// The change is committed; a failure here is retried at the next open or lock.
			let _ = storage::scrub(&local.db);
		}
		Ok(Some(changes))
	}
}

/// What applying `operation` is about to change. Our own additions are stored before they are
/// uploaded, so their echoes are not new.
fn news(tx: &Transaction<'_>, operation: &Operation) -> Result<Changes> {
	let deleted: Option<bool> = tx
		.query_row(
			"SELECT deleted FROM history WHERE id=?",
			[operation.clip_id().to_string()],
			|row| row.get(0),
		)
		.optional()?;
	Ok(Changes {
		added: matches!(operation, Operation::Add { .. }) && deleted.is_none(),
		deleted: matches!(operation, Operation::Delete { .. }) && deleted == Some(false),
	})
}

fn content(text: Option<String>, sealed: Option<String>) -> Result<Content> {
	Ok(match sealed {
		Some(sealed) => {
			Content::Sealed(serde_json::from_str(&sealed).context("decode locked entry")?)
		}
		None => Content::Text(text.context("history entry has no text")?),
	})
}

fn find(db: &Connection, clip_id: Uuid) -> Result<Content> {
	let (text, sealed) = db
		.query_row(
			"SELECT text,sealed FROM visible_history WHERE id=?",
			[clip_id.to_string()],
			|row| Ok((row.get(0)?, row.get(1)?)),
		)
		.context("find clipboard entry")?;
	content(text, sealed)
}

fn queue(db: &mut Connection, mutation: &Mutation) -> Result<()> {
	if !mutation.valid() {
		bail!("text exceeds 1 MiB limit");
	}
	let tx = db.transaction()?;
	// A queued delete only hides its entry until the server accepts it.
	if !matches!(mutation.operation, Operation::Delete { .. }) {
		apply(&tx, mutation, None, None)?;
	}
	tx.execute(
		"INSERT INTO outbox(id,payload,kind,clip_id) VALUES(?,?,?,?)",
		params![
			mutation.id.to_string(),
			serde_json::to_string(mutation)?,
			mutation.operation.kind(),
			mutation.operation.clip_id().to_string()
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

/// A `sequence` marks the server's copy, which replaces an optimistic one. Tombstones always
/// win, and a locked entry never takes plaintext back.
fn apply(
	tx: &Transaction<'_>,
	mutation: &Mutation,
	sequence: Option<u64>,
	device: Option<&str>,
) -> Result<()> {
	match &mutation.operation {
		Operation::Add {
			clip_id,
			content,
			added_at,
		} => {
			let sequence = sequence
				.map(i64::try_from)
				.transpose()
				.context("sequence exceeds SQLite limits")?;
			let sealed = match content {
				Content::Sealed(sealed) => Some(serde_json::to_string(sealed)?),
				Content::Text(_) => None,
			};
			tx.execute(
				"INSERT INTO history(id,text,sealed,deleted,position,sequence,added_at,device)
				VALUES(?1,?2,?3,0,(SELECT COALESCE(MAX(position),0)+1 FROM history),?4,?5,?6)
				ON CONFLICT(id) DO UPDATE SET
				text=CASE WHEN history.sealed IS NULL THEN excluded.text END,
				sealed=COALESCE(history.sealed,excluded.sealed),
				sequence=excluded.sequence,
				added_at=COALESCE(excluded.added_at,history.added_at),
				device=COALESCE(excluded.device,history.device)
				WHERE history.deleted=0 AND excluded.sequence IS NOT NULL",
				params![
					clip_id.to_string(),
					content.text(),
					sealed,
					sequence,
					added_at.and_then(|seconds| i64::try_from(seconds).ok()),
					device
				],
			)?;
		}
		Operation::Rename { clip_id, name } => {
			tx.execute(
				"UPDATE history SET name=NULLIF(?,'') WHERE id=? AND deleted=0",
				params![name, clip_id.to_string()],
			)?;
		}
		Operation::Lock { clip_id, sealed } => lock_stored(tx, *clip_id, sealed)?,
		Operation::Delete { clip_id } => {
			tx.execute(
				"INSERT INTO history(id,text,deleted,position) VALUES(?,NULL,1,0)
				ON CONFLICT(id) DO UPDATE SET text=NULL,sealed=NULL,name=NULL,deleted=1",
				[clip_id.to_string()],
			)?;
		}
	}
	Ok(())
}

/// Replaces every stored copy of the plaintext, including an addition still waiting to upload.
fn lock_stored(tx: &Transaction<'_>, clip_id: Uuid, sealed: &Sealed) -> Result<()> {
	let clip = clip_id.to_string();
	tx.execute(
		"UPDATE history SET text=NULL,sealed=? WHERE id=? AND deleted=0",
		params![serde_json::to_string(sealed)?, clip],
	)?;
	let queued: Vec<String> = tx
		.prepare("SELECT id FROM outbox WHERE clip_id=? AND kind='add'")?
		.query_map([&clip], |row| row.get(0))?
		.collect::<rusqlite::Result<_>>()?;
	for id in queued {
		let mut addition = outbox_mutation(tx, Uuid::parse_str(&id)?)?;
		if let Operation::Add { content, .. } = &mut addition.operation {
			*content = Content::Sealed(sealed.clone());
		}
		tx.execute(
			"UPDATE outbox SET payload=? WHERE id=?",
			params![serde_json::to_string(&addition)?, id],
		)?;
	}
	tx.execute("INSERT OR IGNORE INTO scrub VALUES(1)", [])?;
	Ok(())
}

/// Moves a rejected add's text away from an ID that the server may use for something else.
fn keep_unsent_text(
	tx: &Transaction<'_>,
	clip_id: Uuid,
	content: Content,
	added_at: Option<u64>,
) -> Result<Option<Uuid>> {
	let stored = match &content {
		Content::Text(text) => text.clone(),
		Content::Sealed(sealed) => serde_json::to_string(sealed)?,
	};
	let held_by_server: bool = tx.query_row(
		"SELECT EXISTS(SELECT 1 FROM history
		WHERE id=? AND COALESCE(sealed,text)=? AND sequence IS NOT NULL)",
		params![clip_id.to_string(), stored],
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
			content,
			added_at,
		};
		apply(
			tx,
			&Mutation {
				id: Uuid::new_v4(),
				operation,
			},
			None,
			None,
		)?;
	}
	Ok(Some(recovered))
}

/// One line of at most `limit` characters, for listing an entry.
pub fn excerpt(text: &str, limit: usize) -> String {
	let mut label = String::new();
	let mut length = 0;
	for word in text.split_whitespace() {
		let space = (!label.is_empty()).then_some(' ');
		for character in space.into_iter().chain(word.chars()) {
			if length == limit {
				label.push('…');
				return label;
			}
			label.push(character);
			length += 1;
		}
	}
	if label.is_empty() {
		label.push_str("Blank text");
	}
	label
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
