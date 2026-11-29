use crate::{Pairing, Preferences, json::JsonFile, validate_url};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Deserialize;

/// Returned by `Core::open` when there is no saved credential and none was supplied.
#[derive(Debug)]
pub struct NotPaired;

impl std::fmt::Display for NotPaired {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("new client requires pairing")
	}
}

impl std::error::Error for NotPaired {}

/// The server's change log is not the one the saved cursor belongs to.
#[derive(Debug)]
pub(crate) struct StreamChanged;

impl std::fmt::Display for StreamChanged {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("the server's sync stream was replaced")
	}
}

impl std::error::Error for StreamChanged {}

#[derive(Deserialize)]
struct LegacyState {
	#[serde(flatten)]
	pairing: Pairing,
	settings: serde_json::Value,
	cursor: u64,
}

const OUTBOX_TABLE: &str = "CREATE TABLE IF NOT EXISTS outbox(position INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, payload TEXT NOT NULL, kind TEXT NOT NULL, clip_id TEXT NOT NULL, rejection TEXT);";

fn has_column(tx: &Transaction<'_>, table: &str, column: &str) -> Result<bool> {
	Ok(tx.query_row(
		"SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name=?)",
		[table, column],
		|row| row.get(0),
	)?)
}

/// Older outboxes kept kind and clip ID only inside the JSON payload.
fn add_outbox_columns(tx: &Transaction<'_>) -> Result<()> {
	if !has_column(tx, "outbox", "rejection")? {
		tx.execute_batch("ALTER TABLE outbox ADD COLUMN rejection TEXT;")?;
	}
	tx.execute_batch(
		"DROP VIEW IF EXISTS visible_history;
		DROP VIEW IF EXISTS queued_mutations;
		ALTER TABLE outbox RENAME TO outbox_without_columns;",
	)?;
	tx.execute_batch(OUTBOX_TABLE)?;
	tx.execute_batch(
		"INSERT INTO outbox(position,id,payload,kind,clip_id,rejection)
		SELECT position,id,payload,json_extract(payload,'$.operation.kind'),
		json_extract(payload,'$.operation.clip_id'),rejection FROM outbox_without_columns;
		DROP TABLE outbox_without_columns;",
	)
	.context("migrate queued mutations")
}

pub(crate) fn initialize(
	db: &mut Connection,
	file: &JsonFile,
	initial: Option<Pairing>,
) -> Result<Preferences> {
	let tx = db.transaction()?;
	tx.execute_batch("CREATE TABLE IF NOT EXISTS history(id TEXT PRIMARY KEY, text TEXT, deleted INTEGER NOT NULL, position INTEGER NOT NULL, sequence INTEGER);
	CREATE TABLE IF NOT EXISTS pairing(id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL);
	CREATE TABLE IF NOT EXISTS sync_state(id INTEGER PRIMARY KEY CHECK(id=1), cursor INTEGER NOT NULL, stream TEXT);
	CREATE TABLE IF NOT EXISTS preferences_import(id INTEGER PRIMARY KEY CHECK(id=1), json TEXT NOT NULL);")?;
	tx.execute_batch(OUTBOX_TABLE)?;
	if !has_column(&tx, "outbox", "kind")? {
		add_outbox_columns(&tx)?;
	}
	for (column, definition) in [
		("name", "name TEXT"),
		("sealed", "sealed TEXT"),
		("added_at", "added_at INTEGER"),
		("device", "device TEXT"),
	] {
		if !has_column(&tx, "history", column)? {
			tx.execute_batch(&format!("ALTER TABLE history ADD COLUMN {definition};"))?;
		}
	}
	tx.execute_batch("CREATE TABLE IF NOT EXISTS scrub(id INTEGER PRIMARY KEY CHECK(id=1));")?;
	if !has_column(&tx, "sync_state", "stream")? {
		tx.execute_batch("ALTER TABLE sync_state ADD COLUMN stream TEXT;")?;
	}
	tx.execute_batch(
		"CREATE INDEX IF NOT EXISTS outbox_clip ON outbox(clip_id,kind,position);
		CREATE VIEW IF NOT EXISTS visible_history AS SELECT * FROM history
		WHERE deleted=0 AND NOT EXISTS(SELECT 1 FROM outbox q
		WHERE q.clip_id=history.id AND q.kind='delete' AND q.rejection IS NULL);",
	)?;
	let paired: bool =
		tx.query_row("SELECT EXISTS(SELECT 1 FROM pairing)", [], |row| row.get(0))?;
	if !paired {
		let has_legacy: bool = tx.query_row(
			"SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='state')",
			[],
			|row| row.get(0),
		)?;
		let legacy: Option<String> = if has_legacy {
			tx.query_row("SELECT json FROM state WHERE id=1", [], |row| row.get(0))
				.optional()?
		} else {
			None
		};
		let (pairing, cursor) = if let Some(legacy) = legacy {
			let legacy: LegacyState = serde_json::from_str(&legacy)
				.context("decode authoritative legacy SQLite state")?;
			tx.execute(
				"INSERT INTO preferences_import VALUES(1,?)",
				[serde_json::to_string(&Preferences {
					settings: legacy.settings,
				})?],
			)?;
			(legacy.pairing, legacy.cursor)
		} else {
			(initial.ok_or(NotPaired)?, 0)
		};
		validate_url(&pairing.server_url)?;
		tx.execute(
			"INSERT INTO pairing VALUES(1,?)",
			[serde_json::to_string(&pairing)?],
		)?;
		tx.execute(
			"INSERT INTO sync_state(id,cursor) VALUES(1,?)",
			[i64::try_from(cursor).context("legacy cursor exceeds SQLite limits")?],
		)?;
	}
	tx.commit().context("commit client schema migration")?;
	let pending: Option<String> = db
		.query_row(
			"SELECT json FROM preferences_import WHERE id=1",
			[],
			|row| row.get(0),
		)
		.optional()?;
	let preferences = if let Some(pending) = pending {
		let preferences: Preferences =
			serde_json::from_str(&pending).context("decode staged preferences")?;
		file.write(&preferences)
			.context("durably import staged preferences")?;
		let tx = db.transaction()?;
		tx.execute_batch("DELETE FROM preferences_import; DROP TABLE IF EXISTS state;")?;
		tx.commit().context("finish preferences migration")?;
		preferences
	} else if file.exists() {
		file.read().context("read user preferences")?
	} else {
		let preferences = Preferences::default();
		file.write(&preferences).context("initialize preferences")?;
		preferences
	};
	Ok(preferences)
}

/// Removes replaced plaintext from free pages and the write-ahead log. A failure leaves the
/// request in place for the next open or lock.
pub(crate) fn scrub(db: &Connection) -> Result<()> {
	let pending: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM scrub)", [], |row| row.get(0))?;
	if !pending {
		return Ok(());
	}
	db.execute_batch("VACUUM; DELETE FROM scrub;")?;
	let busy: bool = db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
	if busy {
		db.execute("INSERT OR IGNORE INTO scrub VALUES(1)", [])?;
		bail!("the database is in use");
	}
	Ok(())
}

pub(crate) fn pairing(db: &Connection) -> Result<Pairing> {
	let json: String = db
		.query_row("SELECT json FROM pairing WHERE id=1", [], |row| row.get(0))
		.context("read private pairing record")?;
	serde_json::from_str(&json).context("decode private pairing record")
}

pub(crate) fn cursor(db: &Connection) -> Result<u64> {
	let cursor: i64 = db
		.query_row("SELECT cursor FROM sync_state WHERE id=1", [], |row| {
			row.get(0)
		})
		.context("read committed cursor")?;
	u64::try_from(cursor).context("invalid committed cursor")
}

pub(crate) fn replace_pairing(db: &mut Connection, pairing: &Pairing) -> Result<()> {
	let tx = db.transaction()?;
	tx.execute(
		"UPDATE pairing SET json=? WHERE id=1",
		params![serde_json::to_string(pairing)?],
	)?;
	tx.commit().context("commit replacement pairing")
}

/// Remembers the first stream seen and refuses any other.
pub(crate) fn check_stream(db: &Connection, offered: Option<&str>) -> Result<()> {
	let saved: Option<String> = db
		.query_row("SELECT stream FROM sync_state WHERE id=1", [], |row| {
			row.get(0)
		})
		.context("read sync stream")?;
	match (saved, offered) {
		(None, None) => {}
		(None, Some(offered)) => {
			db.execute("UPDATE sync_state SET stream=? WHERE id=1", [offered])
				.context("save sync stream")?;
		}
		(Some(_), None) => bail!("the server did not identify its sync stream; update the server"),
		(Some(saved), Some(offered)) if saved == offered => {}
		(Some(_), Some(_)) => return Err(StreamChanged.into()),
	}
	Ok(())
}

/// Forgets the cursor and stream. Old server entries keep their order, below the new stream's.
pub(crate) fn reset_stream(db: &mut Connection) -> Result<()> {
	let tx = db.transaction()?;
	let newest: Option<i64> =
		tx.query_row("SELECT MAX(sequence) FROM history", [], |row| row.get(0))?;
	if let Some(newest) = newest.filter(|newest| *newest >= 0) {
		tx.execute("UPDATE history SET sequence=sequence-?-1", [newest])?;
	}
	tx.execute("UPDATE sync_state SET cursor=0,stream=NULL WHERE id=1", [])?;
	tx.commit().context("commit sync stream reset")
}
