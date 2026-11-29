use airclip_protocol::{
	Change, Content, MAX_DEVICE_NAME_BYTES, Mutation, Operation, PAIRING_CODE_DIGITS, PairRequest,
	PairResponse, Sealed, SyncError,
};
use anyhow::{Context, Result, bail};
use rand::{Rng, RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};
use std::{
	path::Path,
	sync::{Mutex, MutexGuard},
	time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub struct Store(Mutex<Connection>);

/// The request was at fault. Any other pairing error is the server's.
#[derive(Debug)]
pub(crate) struct PairingRejected(&'static str);

impl std::fmt::Display for PairingRejected {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str(self.0)
	}
}

impl std::error::Error for PairingRejected {}

// Short codes are guessable, so wrong guesses use them up.
const SHORT_CODE_GUESSES: u32 = 5;

fn short_code() -> String {
	let code = OsRng.gen_range(0..10_u32.pow(PAIRING_CODE_DIGITS as u32));
	format!("{code:0PAIRING_CODE_DIGITS$}")
}

fn is_short_code(value: &str) -> bool {
	value.len() == PAIRING_CODE_DIGITS && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn now() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.unwrap_or_default()
		.as_secs() as i64
}

pub(crate) fn secret() -> String {
	let mut bytes = [0; 32];
	OsRng.fill_bytes(&mut bytes);
	hex::encode(bytes)
}

pub(crate) fn hash(value: &str) -> Vec<u8> {
	Sha256::digest(value.as_bytes()).to_vec()
}

fn is_active(db: &Connection, device: &str) -> Result<bool> {
	Ok(db.query_row(
		"SELECT EXISTS(SELECT 1 FROM devices WHERE id=? AND revoked=0)",
		[device],
		|r| r.get(0),
	)?)
}

/// Removes replaced plaintext from free pages and the write-ahead log. Retried at the next open
/// or lock if another process is in the way.
fn scrub(db: &Connection) {
	let run = || -> Result<()> {
		let pending: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM scrub)", [], |r| r.get(0))?;
		if !pending {
			return Ok(());
		}
		db.execute_batch("VACUUM; DELETE FROM scrub;")?;
		let busy: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
		if busy {
			db.execute("INSERT OR IGNORE INTO scrub VALUES(1)", [])?;
			bail!("the database is in use");
		}
		Ok(())
	};
	if let Err(error) = run() {
		eprintln!("warning: could not yet erase locked text from disk: {error:#}");
	}
}

/// Rewrites the logged additions of a clip so that the log holds no plaintext for it.
fn seal_additions(db: &Connection, clip_id: Uuid, replacement: &Sealed) -> Result<()> {
	let rows: Vec<(i64, String)> = db
		.prepare(
			"SELECT sequence,payload FROM changes
			WHERE json_extract(payload,'$.operation.clip_id')=?
			AND json_extract(payload,'$.operation.kind')='add'",
		)?
		.query_map([clip_id.to_string()], |r| Ok((r.get(0)?, r.get(1)?)))?
		.collect::<rusqlite::Result<_>>()?;
	for (sequence, payload) in rows {
		let mut mutation: Mutation =
			serde_json::from_str(&payload).context("decode logged addition")?;
		if let Operation::Add { content, .. } = &mut mutation.operation {
			*content = Content::Sealed(replacement.clone());
		}
		db.execute(
			"UPDATE changes SET payload=? WHERE sequence=?",
			params![serde_json::to_string(&mutation)?, sequence],
		)?;
	}
	db.execute("INSERT OR IGNORE INTO scrub VALUES(1)", [])?;
	Ok(())
}

/// Mutation IDs are global so that a replacement device can retry its predecessor's work.
fn enforce_unique_mutation_ids(db: &mut Connection) -> Result<()> {
	let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
	let duplicated: bool = tx.query_row(
		"SELECT EXISTS(SELECT 1 FROM changes GROUP BY mutation_id HAVING COUNT(*)>1)",
		[],
		|r| r.get(0),
	)?;
	if duplicated {
		// Clients have already applied these sequences, so the log cannot be rewritten.
		eprintln!(
			"warning: the change log reuses mutation IDs; keeping it without a uniqueness constraint"
		);
		tx.execute_batch("CREATE INDEX IF NOT EXISTS mutation_lookup ON changes(mutation_id);")?;
	} else {
		tx.execute_batch(
			"CREATE UNIQUE INDEX IF NOT EXISTS unique_mutation_id ON changes(mutation_id);
			DROP INDEX IF EXISTS mutation_lookup;",
		)?;
	}
	tx.commit().context("commit server schema migration")
}

impl Store {
	pub fn open(path: impl AsRef<Path>) -> Result<Self> {
		let mut db = Connection::open(path).context("open server database")?;
		db.busy_timeout(std::time::Duration::from_secs(5))?;
		db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
		CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY, name TEXT NOT NULL, token BLOB UNIQUE NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);
		CREATE TABLE IF NOT EXISTS admin(id INTEGER PRIMARY KEY CHECK(id=1), password_hash TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS pairing(code BLOB PRIMARY KEY, expires INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS short_pairing(code BLOB PRIMARY KEY, expires INTEGER NOT NULL, guesses_left INTEGER NOT NULL);
		CREATE TABLE IF NOT EXISTS changes(sequence INTEGER PRIMARY KEY AUTOINCREMENT, device TEXT NOT NULL, mutation_id TEXT NOT NULL, payload TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS stream(id INTEGER PRIMARY KEY CHECK(id=1), uuid TEXT NOT NULL);
		CREATE TABLE IF NOT EXISTS clips(id TEXT PRIMARY KEY, deleted INTEGER NOT NULL);")?;
		db.execute(
			"INSERT OR IGNORE INTO stream VALUES(1,?)",
			[Uuid::new_v4().to_string()],
		)?;
		enforce_unique_mutation_ids(&mut db)?;
		db.execute_batch(
			"PRAGMA secure_delete=ON; CREATE TABLE IF NOT EXISTS scrub(id INTEGER PRIMARY KEY CHECK(id=1));",
		)?;
		scrub(&db);
		Ok(Self(Mutex::new(db)))
	}

	fn db(&self) -> Result<MutexGuard<'_, Connection>> {
		self.0
			.lock()
			.map_err(|_| anyhow::anyhow!("server database lock poisoned"))
	}

	pub(crate) fn stream_id(&self) -> Result<String> {
		let db = self.db()?;
		Ok(db.query_row("SELECT uuid FROM stream WHERE id=1", [], |r| r.get(0))?)
	}

	pub(crate) fn password_hash(&self) -> Result<Option<String>> {
		let db = self.db()?;
		Ok(db
			.query_row("SELECT password_hash FROM admin WHERE id=1", [], |r| {
				r.get(0)
			})
			.optional()?)
	}

	/// The first caller wins; returns false if a password already exists.
	pub(crate) fn set_password_hash(&self, hash: &str) -> Result<bool> {
		let db = self.db()?;
		Ok(db.execute("INSERT OR IGNORE INTO admin VALUES(1,?)", [hash])? == 1)
	}

	pub fn pairing_code(&self) -> Result<String> {
		let code = secret();
		let db = self.db()?;
		db.execute("DELETE FROM pairing WHERE expires <= ?", [now()])?;
		db.execute(
			"INSERT INTO pairing VALUES(?, ?)",
			params![hash(&code), now() + 600],
		)?;
		Ok(code)
	}

	/// A code short enough to type, for admins to hand to another device.
	pub fn short_pairing_code(&self, seconds: u64) -> Result<String> {
		let code = short_code();
		let db = self.db()?;
		db.execute("DELETE FROM short_pairing WHERE expires <= ?", [now()])?;
		db.execute(
			"INSERT OR REPLACE INTO short_pairing VALUES(?, ?, ?)",
			params![
				hash(&code),
				now() + i64::try_from(seconds)?,
				SHORT_CODE_GUESSES
			],
		)?;
		Ok(code)
	}

	pub fn pair(&self, request: PairRequest) -> Result<PairResponse> {
		if request.device_name.is_empty()
			|| request.device_name.len() > MAX_DEVICE_NAME_BYTES
			|| request.device_name.chars().any(char::is_control)
		{
			return Err(PairingRejected("invalid device name").into());
		}
		let mut db = self.db()?;
		let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
		let (code, time) = (hash(&request.code), now());
		let used = tx.execute(
			"DELETE FROM pairing WHERE code=? AND expires>?",
			params![code, time],
		)? + tx.execute(
			"DELETE FROM short_pairing WHERE code=? AND expires>?",
			params![code, time],
		)?;
		if used != 1 {
			if is_short_code(&request.code) {
				tx.execute("UPDATE short_pairing SET guesses_left=guesses_left-1", [])?;
				tx.execute("DELETE FROM short_pairing WHERE guesses_left<=0", [])?;
				tx.commit().context("record failed pairing guess")?;
			}
			return Err(PairingRejected("invalid or expired pairing code").into());
		}
		let response = PairResponse {
			device_id: Uuid::new_v4(),
			token: secret(),
		};
		tx.execute(
			"INSERT INTO devices(id,name,token) VALUES(?,?,?)",
			params![
				response.device_id.to_string(),
				request.device_name,
				hash(&response.token)
			],
		)?;
		tx.commit().context("commit device pairing")?;
		Ok(response)
	}

	pub fn authenticate(&self, token: &str) -> Result<Option<String>> {
		let db = self.db()?;
		Ok(db
			.query_row(
				"SELECT id FROM devices WHERE token=? AND revoked=0",
				[hash(token)],
				|r| r.get(0),
			)
			.optional()?)
	}

	pub fn active(&self, id: &str) -> Result<bool> {
		is_active(&*self.db()?, id)
	}

	pub fn devices(&self) -> Result<Vec<(String, String, bool)>> {
		let db = self.db()?;
		Ok(db
			.prepare("SELECT id,name,revoked FROM devices ORDER BY id")?
			.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
			.collect::<rusqlite::Result<_>>()?)
	}

	pub fn revoke(&self, id: &str) -> Result<()> {
		let db = self.db()?;
		if db.execute("UPDATE devices SET revoked=1 WHERE id=?", [id])? != 1 {
			bail!("device does not exist");
		}
		Ok(())
	}

	pub fn commit(&self, device: &str, mutation: &Mutation) -> Result<()> {
		if !mutation.valid() {
			return Err(SyncError::InvalidMutation.into());
		}
		let payload = serde_json::to_string(mutation)?;
		let mut db = self.db()?;
		let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
		if !is_active(&tx, device)? {
			return Err(SyncError::Unauthorized.into());
		}
		let old: Option<String> = tx
			.query_row(
				"SELECT payload FROM changes WHERE mutation_id=? ORDER BY sequence LIMIT 1",
				params![mutation.id.to_string()],
				|r| r.get(0),
			)
			.optional()?;
		if let Some(old) = old {
			let old: Mutation = serde_json::from_str(&old).context("decode committed mutation")?;
			if old != *mutation && !mutation.is_locked_retry_of(&old) {
				return Err(SyncError::MutationIdConflict.into());
			}
			return Ok(());
		}
		match &mutation.operation {
			Operation::Add { clip_id, .. } => {
				let existing: Option<bool> = tx
					.query_row(
						"SELECT deleted FROM clips WHERE id=?",
						[clip_id.to_string()],
						|r| r.get(0),
					)
					.optional()?;
				if existing == Some(false) {
					return Err(SyncError::ClipIdConflict.into());
				}
				tx.execute(
					"INSERT OR IGNORE INTO clips VALUES(?,0)",
					[clip_id.to_string()],
				)?;
			}
			Operation::Rename { .. } => {}
			Operation::Lock { clip_id, sealed } => seal_additions(&tx, *clip_id, sealed)?,
			Operation::Delete { clip_id } => {
				tx.execute(
					"INSERT INTO clips VALUES(?,1) ON CONFLICT(id) DO UPDATE SET deleted=1",
					[clip_id.to_string()],
				)?;
			}
		}
		tx.execute(
			"INSERT INTO changes(device,mutation_id,payload) VALUES(?,?,?)",
			params![device, mutation.id.to_string(), payload],
		)?;
		tx.commit().context("commit clipboard mutation")?;
		if matches!(mutation.operation, Operation::Lock { .. }) {
			scrub(&db);
		}
		Ok(())
	}

	pub fn changes(&self, after: u64) -> Result<Vec<Change>> {
		let db = self.db()?;
		let mut statement = db.prepare(
			"SELECT c.sequence,c.payload,d.name FROM changes c LEFT JOIN devices d ON d.id=c.device
			WHERE c.sequence>? ORDER BY c.sequence LIMIT ?",
		)?;
		let rows = statement.query_map(
			params![
				i64::try_from(after)?,
				i64::try_from(airclip_protocol::REPLAY_BATCH)?
			],
			|r| {
				Ok((
					r.get::<_, i64>(0)?,
					r.get::<_, String>(1)?,
					r.get::<_, Option<String>>(2)?,
				))
			},
		)?;
		rows.map(|row| {
			let (sequence, payload, device) = row?;
			Ok(Change {
				sequence: u64::try_from(sequence).context("invalid server sequence")?,
				mutation: serde_json::from_str(&payload)?,
				device,
			})
		})
		.collect()
	}

	pub fn latest_sequence(&self) -> Result<u64> {
		let db = self.db()?;
		let sequence: i64 =
			db.query_row("SELECT COALESCE(MAX(sequence),0) FROM changes", [], |row| {
				row.get(0)
			})?;
		Ok(u64::try_from(sequence)?)
	}
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
