use super::*;

fn texts(core: &Core) -> Result<Vec<(Uuid, String)>> {
	Ok(core
		.history()?
		.into_iter()
		.map(|clip| (clip.id, clip.content.text().unwrap_or_default().to_owned()))
		.collect())
}

fn pairing() -> Pairing {
	Pairing {
		server_url: "https://localhost/".into(),
		device_id: Uuid::new_v4(),
		device_token: "ab".repeat(32),
		trusted_ca_pem: None,
	}
}

#[test]
fn capture_restart_copy_and_delete() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("first".into())?.unwrap();
	core.capture("second".into())?;
	core.capture("third".into())?;
	let pending = core.pending()?.unwrap();
	assert!(Core::open(directory.path(), None).is_err());
	core.copy_to(id, |text, write| {
		assert!(
			core.observe(
				text.into(),
				ClipboardEvent {
					write: Some(write),
					revision: Some(1)
				}
			)
			.is_err()
		);
		Ok(Some(1))
	})?;
	assert_eq!(
		core.observe(
			"first".into(),
			ClipboardEvent {
				write: None,
				revision: Some(1)
			}
		)?,
		None
	);
	assert_eq!(core.pending_count()?, 3);
	drop(core);
	let core = Core::open(directory.path(), None)?;
	assert_eq!(core.history()?.len(), 3);
	assert_eq!(core.pending_count()?, 3);
	assert_eq!(core.pending()?, Some(pending));
	core.delete(id)?;
	assert_eq!(core.history()?.len(), 2);
	assert_eq!(core.pending_count()?, 4);
	Ok(())
}

#[test]
fn related_changes_rollback_together_and_sync_never_writes_preferences() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	core.lock()?.db.execute_batch(
		"CREATE TRIGGER fail_outbox BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT,'injected'); END;",
	)?;
	assert!(core.capture("must roll back".into()).is_err());
	assert!(core.history()?.is_empty());
	assert_eq!(core.pending_count()?, 0);
	core.lock()?.db.execute_batch("DROP TRIGGER fail_outbox; CREATE TRIGGER fail_cursor BEFORE UPDATE ON sync_state BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
	let change = Change {
		sequence: 1,
		mutation: Mutation {
			id: Uuid::new_v4(),
			operation: Operation::add(Uuid::new_v4(), "remote"),
		},
		device: None,
	};
	assert!(core.receive(change.clone()).is_err());
	assert!(core.history()?.is_empty());
	assert_eq!(core.cursor()?, 0);
	core.lock()?.db.execute_batch("DROP TRIGGER fail_cursor;")?;
	std::fs::remove_file(directory.path().join("state.json"))?;
	std::fs::create_dir(directory.path().join("state.json"))?;
	let old_settings = core.settings()?;
	assert!(
		core.set_settings(serde_json::json!({"theme":"dark"}))
			.is_err()
	);
	assert_eq!(core.settings()?, old_settings);
	core.receive(change)?;
	assert_eq!(core.cursor()?, 1);
	assert_eq!(core.history()?.len(), 1);
	assert_eq!(core.pending_count()?, 0);
	Ok(())
}

fn legacy_fixture(directory: &Path) -> Result<(Pairing, Vec<Mutation>)> {
	let paired = pairing();
	let db = Connection::open(directory.join("history.sqlite"))?;
	db.execute_batch("CREATE TABLE history(id TEXT PRIMARY KEY,text TEXT,deleted INTEGER NOT NULL,position INTEGER NOT NULL,sequence INTEGER);
	CREATE TABLE outbox(position INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,payload TEXT NOT NULL);
	CREATE TABLE state(id INTEGER PRIMARY KEY CHECK(id=1),json TEXT NOT NULL);")?;
	let mut state = serde_json::to_value(&paired)?;
	state["settings"] = serde_json::json!({"theme":"newer SQLite preference"});
	state["cursor"] = serde_json::json!(5);
	db.execute(
		"INSERT INTO state VALUES(1,?)",
		[serde_json::to_string(&state)?],
	)?;
	let mut mutations = Vec::new();
	for text in ["one", "two", "three"] {
		let mutation = Mutation {
			id: Uuid::new_v4(),
			operation: Operation::add(Uuid::new_v4(), text),
		};
		let Operation::Add {
			clip_id,
			content: Content::Text(text),
			..
		} = &mutation.operation
		else {
			unreachable!()
		};
		db.execute(
			"INSERT INTO history(id,text,deleted,position) VALUES(?,?,0,?)",
			params![
				clip_id.to_string(),
				text,
				i64::try_from(mutations.len())? + 1
			],
		)?;
		db.execute(
			"INSERT INTO outbox(id,payload) VALUES(?,?)",
			params![mutation.id.to_string(), serde_json::to_string(&mutation)?],
		)?;
		mutations.push(mutation);
	}
	state["settings"] = serde_json::json!({"theme":"stale JSON preference"});
	state["device_token"] = serde_json::json!("stale-token");
	state["cursor"] = serde_json::json!(1);
	json::JsonFile::new(directory.join("state.json")).write(&state)?;
	Ok((paired, mutations))
}

fn assert_migrated(core: &Core, paired: &Pairing, expected: &[Mutation]) -> Result<()> {
	assert_eq!(core.cursor()?, 5);
	assert_eq!(core.device_id()?, paired.device_id);
	assert!(core.pairing()?.device_token == paired.device_token);
	assert_eq!(core.history()?.len(), 3);
	let local = core.lock()?;
	let rows = local
		.db
		.prepare("SELECT payload FROM outbox ORDER BY position")?
		.query_map([], |row| row.get::<_, String>(0))?
		.collect::<rusqlite::Result<Vec<_>>>()?;
	let actual = rows
		.iter()
		.map(|payload| serde_json::from_str::<Mutation>(payload))
		.collect::<serde_json::Result<Vec<_>>>()?;
	assert_eq!(actual, expected);
	Ok(())
}

#[test]
fn stale_snapshot_migration_preserves_credentials_cursor_and_order_then_honors_json_edits()
-> Result<()> {
	let directory = tempfile::tempdir()?;
	let (paired, expected) = legacy_fixture(directory.path())?;
	let core = Core::open(directory.path(), None)?;
	assert_migrated(&core, &paired, &expected)?;
	assert_eq!(
		core.settings()?,
		serde_json::json!({"theme":"newer SQLite preference"})
	);
	let json: serde_json::Value = core.preferences_file.read()?;
	assert_eq!(json.as_object().unwrap().len(), 1);
	assert!(json.get("device_token").is_none());
	core.set_settings(
		serde_json::json!({"server_url":"https://attacker.invalid/", "device_token":"inert preference"}),
	)?;
	assert!(core.pairing()?.server_url == paired.server_url);
	assert!(core.pairing()?.device_token == paired.device_token);
	drop(core);
	json::JsonFile::new(directory.path().join("state.json")).write(&Preferences {
		settings: serde_json::json!({"theme":"edited by user"}),
	})?;
	let core = Core::open(directory.path(), None)?;
	assert_migrated(&core, &paired, &expected)?;
	assert_eq!(
		core.settings()?,
		serde_json::json!({"theme":"edited by user"})
	);
	Ok(())
}

#[test]
fn migration_restarts_before_and_after_atomic_preferences_replacement() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let (paired, expected) = legacy_fixture(directory.path())?;
	std::fs::remove_file(directory.path().join("state.json"))?;
	std::fs::create_dir(directory.path().join("state.json"))?;
	assert!(Core::open(directory.path(), None).is_err());
	std::fs::remove_dir(directory.path().join("state.json"))?;
	json::JsonFile::new(directory.path().join("state.json")).write(&Preferences {
		settings: serde_json::json!({"valid_but_stale":true}),
	})?;
	let db = Connection::open(directory.path().join("history.sqlite"))?;
	db.execute_batch("CREATE TRIGGER fail_finish BEFORE DELETE ON preferences_import BEGIN SELECT RAISE(ABORT,'injected'); END;")?;
	assert!(Core::open(directory.path(), None).is_err());
	json::JsonFile::new(directory.path().join("state.json")).write(&Preferences {
		settings: serde_json::json!({"after_crash":true}),
	})?;
	db.execute_batch("DROP TRIGGER fail_finish;")?;
	let core = Core::open(directory.path(), None)?;
	assert_migrated(&core, &paired, &expected)?;
	assert_eq!(
		core.settings()?,
		serde_json::json!({"theme":"newer SQLite preference"})
	);
	drop(core);
	json::JsonFile::new(directory.path().join("state.json")).write(&Preferences {
		settings: serde_json::json!({"after_completed_import":true}),
	})?;
	let core = Core::open(directory.path(), None)?;
	assert_eq!(
		core.settings()?,
		serde_json::json!({"after_completed_import":true})
	);
	Ok(())
}

#[test]
fn clipboard_markers_are_bounded_and_duplicate_notifications_do_not_recapture() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("same text".into())?.unwrap();
	let mut first = None;
	let mut last = None;
	for index in 0..1000 {
		core.copy_to(id, |_, marker| {
			if index == 0 {
				first = Some(marker.clone());
			}
			last = Some(marker);
			Ok(None)
		})?;
	}
	for marker in [first.clone(), first, last.clone(), last] {
		assert_eq!(
			core.observe(
				"same text".into(),
				ClipboardEvent {
					write: marker,
					revision: None
				}
			)?,
			None
		);
	}
	assert_eq!(core.lock()?.clipboard_serial, 1000);
	assert!(core.capture("same text".into())?.is_some());
	assert!(
		core.copy_to(id, |_, _| bail!("injected clipboard failure"))
			.is_err()
	);
	assert!(core.capture("same text".into())?.is_some());
	assert_eq!(core.pending_count()?, 3);
	Ok(())
}

#[test]
fn adapter_defers_early_revisions_and_preserves_identical_user_copies() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("same text".into())?.unwrap();
	core.copy_to(id, |text, _| {
		assert!(
			core.observe(
				text.into(),
				ClipboardEvent {
					write: None,
					revision: Some(1)
				}
			)
			.is_err()
		);
		Ok(Some(1))
	})?;
	for _ in 0..2 {
		assert_eq!(
			core.observe(
				"same text".into(),
				ClipboardEvent {
					write: None,
					revision: Some(1)
				}
			)?,
			None
		);
	}
	core.copy_to(id, |text, _| {
		for revision in [2, 3] {
			assert!(
				core.observe(
					text.into(),
					ClipboardEvent {
						write: None,
						revision: Some(revision)
					}
				)
				.is_err()
			);
		}
		Ok(Some(3))
	})?;
	assert!(
		core.observe(
			"same text".into(),
			ClipboardEvent {
				write: None,
				revision: Some(2)
			}
		)?
		.is_some()
	);
	assert_eq!(
		core.observe(
			"same text".into(),
			ClipboardEvent {
				write: None,
				revision: Some(3)
			}
		)?,
		None
	);
	core.copy_to(id, |_, _| Ok(Some(4)))?;
	// The adapter drains earlier observations before starting the next restore; revision 4 was missed.
	core.copy_to(id, |_, _| Ok(Some(5)))?;
	assert_eq!(
		core.observe(
			"same text".into(),
			ClipboardEvent {
				write: None,
				revision: Some(4)
			}
		)?,
		None
	);
	assert_eq!(
		core.observe(
			"same text".into(),
			ClipboardEvent {
				write: None,
				revision: Some(5)
			}
		)?,
		None
	);
	assert!(
		core.observe(
			"same text".into(),
			ClipboardEvent {
				write: None,
				revision: Some(6)
			}
		)?
		.is_some()
	);
	assert_eq!(core.pending_count()?, 3);
	Ok(())
}

#[test]
fn deletion_wins_and_gaps_do_not_advance_cursor() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = Uuid::new_v4();
	let add = Mutation {
		id: Uuid::new_v4(),
		operation: Operation::add(id, "late add"),
	};
	assert!(
		core.receive(Change {
			sequence: 2,
			mutation: add.clone(),
			device: None,
		})
		.is_err()
	);
	assert_eq!(core.cursor()?, 0);
	core.delete(id)?;
	core.receive(Change {
		sequence: 1,
		mutation: add.clone(),
		device: None,
	})?;
	core.receive(Change {
		sequence: 1,
		mutation: add,
		device: None,
	})?;
	assert!(core.history()?.is_empty());
	assert_eq!(core.cursor()?, 1);
	assert!(
		core.capture("x".repeat(airclip_protocol::MAX_TEXT_BYTES + 1))
			.is_err()
	);
	assert_eq!(core.pending_count()?, 1);
	Ok(())
}

#[test]
fn reject_insecure_origins() {
	for url in [
		"http://localhost/",
		"https://user:token@localhost/",
		"https://localhost/?token=x",
		"https://localhost/path",
	] {
		assert!(validate_url(url).is_err());
	}
}

#[test]
fn local_pending_entries_sort_above_replay_then_use_server_order() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let local_id = core.capture("local newest".into())?.unwrap();
	let pending = core.pending()?.unwrap();
	let remote_id = Uuid::new_v4();
	core.receive(Change {
		sequence: 1,
		mutation: Mutation {
			id: Uuid::new_v4(),
			operation: Operation::add(remote_id, "older remote"),
		},
		device: None,
	})?;
	assert_eq!(core.history()?[0].id, local_id);
	core.receive(Change {
		sequence: 2,
		mutation: pending,
		device: None,
	})?;
	assert_eq!(
		core.history()?
			.iter()
			.map(|clip| clip.id)
			.collect::<Vec<_>>(),
		vec![local_id, remote_id]
	);
	Ok(())
}

#[cfg(unix)]
#[test]
fn existing_directory_permissions_are_untouched_and_new_directories_are_private() -> Result<()> {
	use std::os::unix::fs::PermissionsExt;
	let directory = tempfile::tempdir()?;
	std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o750))?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	assert_eq!(
		std::fs::metadata(directory.path())?.permissions().mode() & 0o777,
		0o750
	);
	drop(core);
	let path = directory.path().join("new");
	let _core = Core::open(&path, Some(pairing()))?;
	assert_eq!(std::fs::metadata(path)?.permissions().mode() & 0o777, 0o700);
	Ok(())
}

#[test]
fn rejected_delete_retains_text_and_can_be_discarded() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("recover me".into())?.unwrap();
	core.acknowledge(core.pending()?.unwrap().id)?;
	core.delete(id)?;
	let deletion = core.pending()?.unwrap();
	assert!(core.history()?.is_empty());
	let text: String = core.lock()?.db.query_row(
		"SELECT text FROM history WHERE id=?",
		[id.to_string()],
		|row| row.get(0),
	)?;
	assert_eq!(text, "recover me");
	core.reject(deletion.id, SyncError::MutationIdConflict)?;
	assert_eq!(core.history()?[0].content.text(), Some("recover me"));
	core.capture("unrelated".into())?;
	assert!(matches!(
		core.pending()?.unwrap().operation,
		Operation::Add { .. }
	));
	core.discard_rejected(deletion.id)?;
	assert!(core.rejections()?.is_empty());
	assert!(core.history()?.iter().any(|clip| clip.id == id));
	drop(core);
	let core = Core::open(directory.path(), None)?;
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == id && clip.content.text() == Some("recover me"))
	);
	assert_eq!(core.pending_count()?, 1);
	Ok(())
}

#[test]
fn rejected_add_blocks_its_delete_but_not_unrelated_uploads() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("recover rejected add".into())?.unwrap();
	let addition = core.pending()?.unwrap();
	core.delete(id)?;
	core.capture("unrelated upload".into())?;
	core.reject(addition.id, SyncError::ClipIdConflict)?;
	let unrelated = core.pending()?.unwrap();
	assert!(matches!(unrelated.operation, Operation::Add { clip_id, .. } if clip_id != id));
	core.acknowledge(unrelated.id)?;
	assert!(core.pending()?.is_none());
	assert_eq!(core.pending_count()?, 2);
	let recovered = core.discard_rejected(addition.id)?.unwrap();
	assert_ne!(recovered, id);
	assert_eq!(core.pending_count()?, 0);
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == recovered && clip.content.text() == Some("recover rejected add"))
	);
	Ok(())
}

#[test]
fn queued_add_then_delete_stays_hidden_through_ack_and_replay() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("delete after upload".into())?.unwrap();
	let addition = core.pending()?.unwrap();
	core.delete(id)?;
	assert!(core.history()?.is_empty());
	core.receive(Change {
		sequence: 1,
		mutation: addition.clone(),
		device: None,
	})?;
	assert!(core.history()?.is_empty());
	core.acknowledge(addition.id)?;
	let deletion = core.pending()?.unwrap();
	core.acknowledge(deletion.id)?;
	assert!(core.history()?.is_empty());
	assert_eq!(core.cursor()?, 1);
	core.receive(Change {
		sequence: 2,
		mutation: deletion,
		device: None,
	})?;
	assert!(core.history()?.is_empty());
	assert_eq!(core.cursor()?, 2);
	let text: Option<String> = core.lock()?.db.query_row(
		"SELECT text FROM history WHERE id=?",
		[id.to_string()],
		|row| row.get(0),
	)?;
	assert!(text.is_none());
	Ok(())
}

#[test]
fn invalid_local_pairing_is_terminal_and_releases_the_worker_slot() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let original = pairing();
	let core = Core::open(directory.path(), Some(original.clone()))?;
	let mut invalid = vec![
		rusqlite::types::Value::Text("not JSON".to_string()),
		rusqlite::types::Value::Blob(vec![0xff]),
	];
	for (key, value) in [
		("server_url", serde_json::json!("http://localhost/")),
		("device_id", serde_json::json!(Uuid::nil())),
		("device_token", serde_json::json!("malformed\r\ntoken")),
		("device_token", serde_json::json!("z".repeat(64))),
		("trusted_ca_pem", serde_json::json!("not PEM")),
		(
			"trusted_ca_pem",
			serde_json::json!("-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----\n"),
		),
	] {
		let mut record = serde_json::to_value(&original)?;
		record[key] = value;
		invalid.push(rusqlite::types::Value::Text(serde_json::to_string(
			&record,
		)?));
	}
	for record in invalid {
		core.lock()?
			.db
			.execute("UPDATE pairing SET json=? WHERE id=1", [record])?;
		let worker = core.start_sync()?;
		let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
		loop {
			if matches!(worker.status(), SyncStatus::Failed { .. }) {
				break;
			}
			assert!(
				std::time::Instant::now() < deadline,
				"invalid local pairing did not become terminal"
			);
			std::thread::sleep(std::time::Duration::from_millis(1));
		}
		worker.shutdown()?;
		assert!(!core.sync_active.load(std::sync::atomic::Ordering::Acquire));
	}
	Ok(())
}

fn add(clip_id: Uuid, text: &str) -> Mutation {
	Mutation {
		id: Uuid::new_v4(),
		operation: Operation::add(clip_id, text),
	}
}

#[test]
fn server_text_replaces_an_optimistic_add_with_the_same_clip_id() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("local text".into())?.unwrap();
	core.receive(Change {
		sequence: 1,
		mutation: add(id, "server text"),
		device: None,
	})?;
	assert_eq!(texts(&core)?, [(id, "server text".to_owned())]);
	assert_eq!(core.cursor()?, 1);
	assert_eq!(core.pending_count()?, 1);
	Ok(())
}

#[test]
fn late_add_after_a_committed_delete_stays_deleted() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = Uuid::new_v4();
	core.receive(Change {
		sequence: 1,
		mutation: Mutation {
			id: Uuid::new_v4(),
			operation: Operation::Delete { clip_id: id },
		},
		device: None,
	})?;
	assert_eq!(core.pending_count()?, 0);
	core.receive(Change {
		sequence: 2,
		mutation: add(id, "too late"),
		device: None,
	})?;
	assert!(core.history()?.is_empty());
	assert_eq!(core.cursor()?, 2);
	let text: Option<String> = core.lock()?.db.query_row(
		"SELECT text FROM history WHERE id=?",
		[id.to_string()],
		|row| row.get(0),
	)?;
	assert!(text.is_none());
	Ok(())
}

#[test]
fn discarded_rejected_text_survives_under_its_own_identity() -> Result<()> {
	for server_sends_first in [true, false] {
		let directory = tempfile::tempdir()?;
		let core = Core::open(directory.path(), Some(pairing()))?;
		let id = core.capture("rejected text".into())?.unwrap();
		let rejected = core.pending()?.unwrap().id;
		let theirs = Change {
			sequence: 1,
			mutation: add(id, "server text"),
			device: None,
		};
		if server_sends_first {
			core.receive(theirs.clone())?;
		}
		core.reject(rejected, SyncError::ClipIdConflict)?;
		core.discard_rejected(rejected)?;
		if !server_sends_first {
			core.receive(theirs)?;
		}
		let history = core.history()?;
		assert_eq!(history.len(), 2, "{history:?}");
		assert!(
			history
				.iter()
				.any(|clip| clip.id == id && clip.content.text() == Some("server text"))
		);
		assert!(
			history
				.iter()
				.any(|clip| clip.id != id && clip.content.text() == Some("rejected text"))
		);
		assert_eq!(core.pending_count()?, 0);
	}
	Ok(())
}

#[test]
fn json_outbox_migrates_with_order_rejections_and_blocked_deletes_intact() -> Result<()> {
	let directory = tempfile::tempdir()?;
	drop(Core::open(directory.path(), Some(pairing()))?);
	let (rejected_clip, deleted_clip) = (Uuid::new_v4(), Uuid::new_v4());
	let delete = |clip_id| Mutation {
		id: Uuid::new_v4(),
		operation: Operation::Delete { clip_id },
	};
	let queued = [
		add(rejected_clip, "rejected"),
		delete(rejected_clip),
		add(deleted_clip, "deleted"),
		delete(deleted_clip),
	];
	let db = Connection::open(directory.path().join("history.sqlite"))?;
	// The layout before kind and clip ID were columns.
	db.execute_batch(
		"DROP VIEW visible_history; DROP TABLE outbox;
		CREATE TABLE outbox(position INTEGER PRIMARY KEY AUTOINCREMENT, id TEXT UNIQUE NOT NULL, payload TEXT NOT NULL, rejection TEXT);
		CREATE VIEW queued_mutations AS SELECT position,id,payload,rejection,
		json_extract(payload,'$.operation.kind') AS kind,
		json_extract(payload,'$.operation.clip_id') AS clip_id FROM outbox;
		CREATE INDEX queued_clip_kind ON outbox(json_extract(payload,'$.operation.clip_id'),json_extract(payload,'$.operation.kind'),rejection,position);
		CREATE VIEW visible_history AS SELECT * FROM history WHERE deleted=0 AND NOT EXISTS(
		SELECT 1 FROM queued_mutations q WHERE q.clip_id=history.id AND q.kind='delete' AND q.rejection IS NULL);
		ALTER TABLE sync_state DROP COLUMN stream;
		UPDATE sync_state SET cursor=7;",
	)?;
	for (position, mutation) in (1i64..).zip(&queued) {
		if let Operation::Add {
			clip_id,
			content: Content::Text(text),
			..
		} = &mutation.operation
		{
			db.execute(
				"INSERT INTO history(id,text,deleted,position) VALUES(?,?,0,?)",
				params![clip_id.to_string(), text, position],
			)?;
		}
		db.execute(
			"INSERT INTO outbox(position,id,payload,rejection) VALUES(?,?,?,?)",
			params![
				position * 10,
				mutation.id.to_string(),
				serde_json::to_string(mutation)?,
				(position == 1).then_some("\"clip_id_conflict\"")
			],
		)?;
	}
	drop(db);
	for _ in 0..2 {
		let core = Core::open(directory.path(), None)?;
		assert_eq!(core.cursor()?, 7);
		assert_eq!(core.pending_count()?, 4);
		assert_eq!(core.rejections()?[0].clip_id, rejected_clip);
		// Queued deletes hide both clips, including the one blocked behind a rejected add.
		assert!(core.history()?.is_empty());
		assert_eq!(core.pending()?.as_ref(), Some(&queued[2]));
	}
	let core = Core::open(directory.path(), None)?;
	core.acknowledge(queued[2].id)?;
	assert_eq!(core.pending()?.as_ref(), Some(&queued[3]));
	core.acknowledge(queued[3].id)?;
	assert!(core.pending()?.is_none());
	let recovered = core.discard_rejected(queued[0].id)?.unwrap();
	assert_eq!(core.pending_count()?, 0);
	assert_eq!(texts(&core)?, [(recovered, "rejected".to_owned())]);
	core.capture("queued after migration".into())?;
	assert_eq!(core.pending_count()?, 1);
	Ok(())
}

#[test]
fn accepting_a_new_stream_keeps_old_history_in_order_below_it() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	for (sequence, text) in [(1, "old first"), (2, "old second")] {
		core.receive(Change {
			sequence,
			mutation: add(Uuid::new_v4(), text),
			device: None,
		})?;
	}
	core.capture("unsent".into())?;
	for _ in 0..2 {
		core.accept_new_stream()?;
		assert_eq!(core.cursor()?, 0);
		assert_eq!(core.pending_count()?, 1);
	}
	core.receive(Change {
		sequence: 1,
		mutation: add(Uuid::new_v4(), "new"),
		device: None,
	})?;
	let texts: Vec<_> = core
		.history()?
		.into_iter()
		.map(|clip| clip.content.text().unwrap().to_owned())
		.collect();
	assert_eq!(texts, ["unsent", "new", "old second", "old first"]);
	Ok(())
}

#[test]
fn history_revision_moves_only_when_stored_data_changes() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let before = core.revision()?;
	core.history()?;
	assert_eq!(core.revision()?, before);
	let id = core.capture("one".into())?.unwrap();
	let captured = core.revision()?;
	assert_ne!(captured, before);
	core.receive(Change {
		sequence: 1,
		mutation: Mutation {
			id: Uuid::new_v4(),
			operation: Operation::add(Uuid::new_v4(), "remote"),
		},
		device: None,
	})?;
	let received = core.revision()?;
	assert_ne!(received, captured);
	core.delete(id)?;
	assert_ne!(core.revision()?, received);
	Ok(())
}

/// True if any file under the directory holds the bytes, including SQLite free pages and WAL.
fn on_disk(directory: &Path, needle: &str) -> Result<bool> {
	for entry in std::fs::read_dir(directory)? {
		let path = entry?.path();
		// The lock file cannot be read on Windows while held, and holds nothing.
		if path.is_file()
			&& path.file_name().is_some_and(|name| name != "client.lock")
			&& std::fs::read(path)?
				.windows(needle.len())
				.any(|window| window == needle.as_bytes())
		{
			return Ok(true);
		}
	}
	Ok(false)
}

#[test]
fn a_locked_entry_leaves_no_plaintext_on_disk() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let secret = "correct-horse-battery-staple ".repeat(500);
	let id = core.capture(secret.clone())?.unwrap();
	assert!(on_disk(directory.path(), "correct-horse")?);
	assert!(core.lock_entry(id, "").is_err());
	core.lock_entry(id, "open sesame")?;
	assert!(!on_disk(directory.path(), "correct-horse")?);
	assert!(core.lock_entry(id, "again").is_err());
	assert!(core.copy_to(id, |_, _| Ok(None)).is_err());
	let error = core.unlock_text(id, "wrong").unwrap_err();
	assert!(error.is::<WrongPassword>(), "{error:#}");
	drop(core);
	let core = Core::open(directory.path(), None)?;
	assert_eq!(core.unlock_text(id, "open sesame")?, secret);
	assert!(core.history()?[0].content.text().is_none());
	// The addition still waiting to upload carries the sealed text, ahead of the lock itself.
	let queued = core.pending()?.unwrap();
	assert!(matches!(
		queued.operation,
		Operation::Add {
			content: Content::Sealed(_),
			..
		}
	));
	// The server's echo of an earlier plaintext upload must not bring it back.
	core.receive(Change {
		sequence: 1,
		mutation: Mutation {
			id: queued.id,
			operation: Operation::add(id, secret),
		},
		device: Some("laptop".into()),
	})?;
	assert!(core.history()?[0].content.text().is_none());
	assert_eq!(core.history()?[0].device.as_deref(), Some("laptop"));
	assert!(!on_disk(directory.path(), "correct-horse")?);
	Ok(())
}

#[test]
fn names_are_stored_and_removed_and_new_entries_are_dated() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("text".into())?.unwrap();
	let entry = core.history()?.remove(0);
	assert!(entry.added_at.is_some());
	assert!(entry.local);
	assert_eq!(entry.name, None);
	core.rename(id, "  Shopping list ")?;
	assert_eq!(core.history()?[0].name.as_deref(), Some("Shopping list"));
	assert!(core.rename(id, "two\nlines").is_err());
	assert!(core.rename(Uuid::new_v4(), "missing").is_err());
	core.rename(id, "")?;
	assert_eq!(core.history()?[0].name, None);
	assert_eq!(core.pending_count()?, 3);
	Ok(())
}

#[test]
fn discarding_a_rejected_add_keeps_its_lock_and_drops_queued_changes() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pairing()))?;
	let id = core.capture("rejected secret".into())?.unwrap();
	let rejected = core.pending()?.unwrap().id;
	core.reject(rejected, SyncError::ClipIdConflict)?;
	core.rename(id, "kept")?;
	core.lock_entry(id, "pw")?;
	assert!(core.pending()?.is_none());
	let recovered = core.discard_rejected(rejected)?.unwrap();
	assert_eq!(core.pending_count()?, 0);
	assert_eq!(core.history()?[0].name.as_deref(), Some("kept"));
	assert_eq!(core.unlock_text(recovered, "pw")?, "rejected secret");
	Ok(())
}

#[test]
fn a_held_credential_never_reaches_disk_and_can_be_replaced() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let mut credential = pairing();
	credential.device_token = "0123456789abcdef".repeat(4);
	let core = Core::open_with_credential(directory.path(), credential.clone())?;
	core.capture("kept".into())?;
	assert_eq!(core.pairing()?.device_token, credential.device_token);
	assert!(core.repair("123456".into(), "phone".into()).is_err());
	drop(core);
	assert!(!on_disk(directory.path(), &credential.device_token)?);

	let mut replacement = pairing();
	replacement.device_token = "fedcba9876543210".repeat(4);
	let core = Core::open_with_credential(directory.path(), replacement.clone())?;
	assert_eq!(core.device_id()?, replacement.device_id);
	assert_eq!(core.pairing()?.device_token, replacement.device_token);
	assert_eq!(core.history()?.len(), 1);
	drop(core);
	assert!(!on_disk(directory.path(), &replacement.device_token)?);

	let elsewhere = Pairing {
		server_url: "https://example.com/".into(),
		..replacement
	};
	assert!(Core::open_with_credential(directory.path(), elsewhere).is_err());
	Ok(())
}
