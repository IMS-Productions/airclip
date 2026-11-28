use super::*;

fn request(code: String) -> PairRequest {
	PairRequest {
		code,
		device_name: "test".into(),
	}
}

#[test]
fn pairing_is_single_use_expires_and_rolls_back_on_registration_failure() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Store::open(directory.path().join("server.sqlite"))?;
	let code = store.pairing_code()?;
	store.0.lock().unwrap().execute_batch(
		"CREATE TRIGGER fail_device BEFORE INSERT ON devices BEGIN SELECT RAISE(ABORT,'injected'); END;",
	)?;
	assert!(store.pair(request(code.clone())).is_err());
	store
		.0
		.lock()
		.unwrap()
		.execute_batch("DROP TRIGGER fail_device;")?;
	let paired = store.pair(request(code.clone()))?;
	assert!(store.pair(request(code)).is_err());
	assert_eq!(
		store.authenticate(&paired.token)?,
		Some(paired.device_id.to_string())
	);
	let saved: Vec<u8> =
		store
			.0
			.lock()
			.unwrap()
			.query_row("SELECT token FROM devices", [], |r| r.get(0))?;
	assert_eq!(saved, hash(&paired.token));
	assert_ne!(saved, paired.token.as_bytes());
	let expired = store.pairing_code()?;
	store
		.0
		.lock()
		.unwrap()
		.execute("UPDATE pairing SET expires=?", [now() - 1])?;
	assert!(store.pair(request(expired)).is_err());
	assert_eq!(store.devices()?.len(), 1);
	Ok(())
}

#[test]
fn retries_are_idempotent_and_revoked_devices_cannot_commit() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let path = directory.path().join("server.sqlite");
	let store = Store::open(&path)?;
	let paired = store.pair(request(store.pairing_code()?))?;
	let device = paired.device_id.to_string();
	let mut mutation = Mutation {
		id: Uuid::new_v4(),
		operation: Operation::Add {
			clip_id: Uuid::new_v4(),
			text: "one".into(),
		},
	};
	store.commit(&device, &mutation)?;
	drop(store);
	let store = Store::open(&path)?;
	store.commit(&device, &mutation)?;
	assert_eq!(store.changes(0)?.len(), 1);
	let original = mutation.clone();
	mutation.operation = Operation::Delete {
		clip_id: Uuid::new_v4(),
	};
	assert!(store.commit(&device, &mutation).is_err());
	store.revoke(&device)?;
	assert!(store.authenticate(&paired.token)?.is_none());
	assert!(store.commit(&device, &mutation).is_err());
	assert_eq!(store.changes(0)?.len(), 1);
	let replacement = store.pair(request(store.pairing_code()?))?;
	store.commit(&replacement.device_id.to_string(), &original)?;
	assert_eq!(store.changes(0)?.len(), 1);
	Ok(())
}

#[test]
fn short_codes_are_six_digits_and_wrong_guesses_use_them_up() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Store::open(directory.path().join("server.sqlite"))?;
	let wrong = |codes: &[&String]| {
		(0..)
			.map(|n| format!("{n:06}"))
			.find(|guess| !codes.contains(&guess))
			.unwrap()
	};

	let code = store.short_pairing_code(120)?;
	assert_eq!(code.len(), 6);
	assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
	for _ in 0..4 {
		assert!(store.pair(request(wrong(&[&code]))).is_err());
	}
	// Input that could never match a short code is not a guess.
	assert!(store.pair(request("not a code".into())).is_err());
	store.pair(request(code.clone()))?;
	assert!(store.pair(request(code)).is_err());

	let long = store.pairing_code()?;
	let first = store.short_pairing_code(120)?;
	let second = store.short_pairing_code(120)?;
	for _ in 0..5 {
		assert!(store.pair(request(wrong(&[&first, &second]))).is_err());
	}
	assert!(store.pair(request(first)).is_err());
	assert!(store.pair(request(second)).is_err());
	store.pair(request(long))?;

	let expired = store.short_pairing_code(0)?;
	assert!(store.pair(request(expired)).is_err());
	assert_eq!(store.devices()?.len(), 2);
	Ok(())
}

fn device(store: &Store) -> Result<String> {
	Ok(store
		.pair(request(store.pairing_code()?))?
		.device_id
		.to_string())
}

fn addition(text: &str) -> Mutation {
	Mutation {
		id: Uuid::new_v4(),
		operation: Operation::Add {
			clip_id: Uuid::new_v4(),
			text: text.into(),
		},
	}
}

#[test]
fn a_retry_is_recognised_across_devices_and_serializations() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Store::open(directory.path().join("server.sqlite"))?;
	let (first, second) = (device(&store)?, device(&store)?);
	let mutation = addition("once");
	store.commit(&first, &mutation)?;
	let Operation::Add { clip_id, .. } = mutation.operation else {
		unreachable!()
	};
	// The same mutation, written with another key order and spacing.
	store.0.lock().unwrap().execute(
		"UPDATE changes SET payload=?",
		[format!(
			r#"{{ "operation": {{ "text": "once", "clip_id": "{clip_id}", "kind": "add" }}, "id": "{}" }}"#,
			mutation.id
		)],
	)?;
	store.commit(&second, &mutation)?;
	assert_eq!(store.latest_sequence()?, 1);

	let mut different = addition("something else");
	different.id = mutation.id;
	let error = store.commit(&second, &different).unwrap_err();
	assert_eq!(
		error.downcast_ref::<SyncError>(),
		Some(&SyncError::MutationIdConflict)
	);
	let duplicate = store.0.lock().unwrap().execute(
		"INSERT INTO changes(device,mutation_id,payload) VALUES(?,?,'{}')",
		params![second, mutation.id.to_string()],
	);
	assert!(duplicate.is_err(), "schema allowed a reused mutation ID");
	Ok(())
}

#[test]
fn existing_logs_gain_the_constraint_only_when_their_ids_are_unique() -> Result<()> {
	for duplicated in [false, true] {
		let directory = tempfile::tempdir()?;
		let path = directory.path().join("server.sqlite");
		let mutation = addition("legacy");
		let payload = serde_json::to_string(&mutation)?;
		let db = Connection::open(&path)?;
		db.execute_batch(
			"CREATE TABLE changes(sequence INTEGER PRIMARY KEY AUTOINCREMENT, device TEXT NOT NULL, mutation_id TEXT NOT NULL, payload TEXT NOT NULL, UNIQUE(device, mutation_id));
			CREATE INDEX mutation_lookup ON changes(mutation_id);",
		)?;
		let devices: &[&str] = if duplicated { &["a", "b"] } else { &["a"] };
		for device in devices {
			db.execute(
				"INSERT INTO changes(device,mutation_id,payload) VALUES(?,?,?)",
				params![device, mutation.id.to_string(), payload],
			)?;
		}
		drop(db);
		let stream = Store::open(&path)?.stream_id()?;
		let store = Store::open(&path)?;
		assert_eq!(store.stream_id()?, stream);
		assert_eq!(store.changes(0)?.len(), devices.len());
		let retrying = device(&store)?;
		store.commit(&retrying, &mutation)?;
		assert_eq!(store.changes(0)?.len(), devices.len());
		let constrained: bool = store.0.lock().unwrap().query_row(
			"SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='unique_mutation_id')",
			[],
			|r| r.get(0),
		)?;
		assert_eq!(constrained, !duplicated);
	}
	Ok(())
}
