mod common;

use airclip_core::{Core, ServerAddress, ServerError, SyncStatus, pair};
use airclip_server::Store;
use anyhow::Result;
use common::TlsServer;
use std::{
	sync::{Arc, Barrier},
	time::{Duration, Instant},
};

const PASSWORD: &str = "correct horse battery";

struct Fixture {
	directory: tempfile::TempDir,
	server: TlsServer,
}

impl Fixture {
	async fn start() -> Result<Self> {
		let directory = tempfile::tempdir()?;
		let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
		let server = TlsServer::start(airclip_server::router(store)).await?;
		Ok(Self { directory, server })
	}

	fn address(&self) -> Result<ServerAddress> {
		ServerAddress::from_url(&self.server.url, Some(self.server.pem.clone()))
	}
}

async fn blocking<T: Send + 'static>(
	work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
	tokio::task::spawn_blocking(work).await?
}

fn kind<T>(result: Result<T>) -> ServerError {
	match result {
		Ok(_) => panic!("request unexpectedly succeeded"),
		Err(error) => error
			.downcast_ref::<ServerError>()
			.cloned()
			.unwrap_or_else(|| panic!("untyped error: {error:#}")),
	}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_setup_admin_login_and_code_issuance() -> Result<()> {
	let fixture = Fixture::start().await?;
	let address = fixture.address()?;
	let database = fixture.directory.path().join("server.sqlite");
	blocking(move || {
		assert!(!address.master_password_set()?);
		assert_eq!(kind(address.log_in(PASSWORD)), ServerError::NotSetUp);
		assert_eq!(
			kind(address.set_master_password("short")),
			ServerError::PasswordNotAccepted
		);
		let first = address.set_master_password(PASSWORD)?;
		assert!(address.master_password_set()?);
		assert_eq!(
			kind(address.set_master_password("another password")),
			ServerError::AlreadySetUp
		);
		assert_eq!(
			kind(address.log_in("wrong password")),
			ServerError::WrongPassword
		);
		let second = address.log_in(PASSWORD)?;
		let code = second.pairing_code()?;
		assert_eq!(code.expires_in, Duration::from_secs(120));
		let db = rusqlite::Connection::open(&database)?;
		let remaining: i64 = db.query_row(
			"SELECT expires - CAST(strftime('%s','now') AS INTEGER) FROM short_pairing",
			[],
			|row| row.get(0),
		)?;
		assert!((118..=120).contains(&remaining), "{remaining}");
		assert_eq!(code.code.len(), 6);
		assert!(code.code.bytes().all(|byte| byte.is_ascii_digit()));
		let stored: String =
			db.query_row("SELECT password_hash FROM admin", [], |row| row.get(0))?;
		assert!(stored.starts_with("$argon2id$"));
		assert!(!stored.contains(PASSWORD));
		assert!(first.pairing_code().is_ok());
		let pairing = address.pair(code.code.clone(), "second device".into())?;
		assert_eq!(pairing.server_url, address.url());
		assert_eq!(
			kind(address.pair(code.code, "third device".into())),
			ServerError::InvalidPairingCode
		);
		assert_eq!(
			kind(address.pair("not a code".into(), "third device".into())),
			ServerError::InvalidPairingCode
		);
		let expired = second.pairing_code()?;
		db.execute("UPDATE short_pairing SET expires = 0", [])?;
		assert_eq!(
			kind(address.pair(expired.code, "late device".into())),
			ServerError::InvalidPairingCode
		);
		Ok(())
	})
	.await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_failure_during_pairing_is_not_reported_as_a_bad_code() -> Result<()> {
	let fixture = Fixture::start().await?;
	let address = fixture.address()?;
	let database = fixture.directory.path().join("server.sqlite");
	blocking(move || {
		let code = Store::open(&database)?.pairing_code()?;
		let db = rusqlite::Connection::open(&database)?;
		db.execute_batch(
			"CREATE TRIGGER fail_device BEFORE INSERT ON devices BEGIN SELECT RAISE(ABORT,'injected'); END;",
		)?;
		assert_eq!(
			kind(address.pair(code.clone(), "device".into())),
			ServerError::Unexpected(503)
		);
		db.execute_batch("DROP TRIGGER fail_device;")?;
		address.pair(code, "device".into())?;
		Ok(())
	})
	.await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admin_and_device_credentials_are_not_interchangeable() -> Result<()> {
	let fixture = Fixture::start().await?;
	let address = fixture.address()?;
	let directory = fixture.directory.path().join("client");
	let (url, pem) = (fixture.server.url.clone(), fixture.server.pem.clone());
	blocking(move || {
		let admin = address.set_master_password(PASSWORD)?;
		let pairing = address.pair(admin.pairing_code()?.code, "device".into())?;
		let client = reqwest::blocking::Client::builder()
			.add_root_certificate(reqwest::Certificate::from_pem(pem.as_bytes())?)
			.build()?;
		for token in [None, Some(pairing.device_token.as_str()), Some("junk")] {
			let mut request = client.post(format!("{url}admin/pairing-code"));
			if let Some(token) = token {
				request = request.bearer_auth(token);
			}
			assert_eq!(request.send()?.status().as_u16(), 401);
		}
		// An admin session token must not open the clipboard stream.
		let session: serde_json::Value = client
			.post(format!("{url}admin/session"))
			.header("content-type", "application/json")
			.body(serde_json::json!({ "password": PASSWORD }).to_string())
			.send()?
			.text()?
			.parse()?;
		let mut imposter = pairing;
		imposter.device_token = session["token"].as_str().unwrap().into();
		let core = Core::open(directory, Some(imposter))?;
		let sync = core.start_sync()?;
		let deadline = Instant::now() + Duration::from_secs(20);
		while sync.status() != SyncStatus::Unauthorized {
			assert!(Instant::now() < deadline, "{:?}", sync.status());
			std::thread::sleep(Duration::from_millis(20));
		}
		sync.shutdown()
	})
	.await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_redemption_of_one_code_registers_one_device() -> Result<()> {
	let fixture = Fixture::start().await?;
	let database = fixture.directory.path().join("server.sqlite");
	// Two daemons over one database, so the database rather than an in-process lock decides.
	let other = TlsServer::start(airclip_server::router(Arc::new(Store::open(&database)?))).await?;
	for round in 0..10 {
		let code = Store::open(&database)?.short_pairing_code(120)?;
		let barrier = Arc::new(Barrier::new(2));
		let attempts = [&fixture.server, &other].map(|server| {
			let (url, pem, code, barrier) = (
				server.url.clone(),
				server.pem.clone(),
				code.clone(),
				barrier.clone(),
			);
			tokio::task::spawn_blocking(move || {
				barrier.wait();
				pair(&url, code, "racer".into(), Some(pem))
			})
		});
		let mut succeeded = 0;
		for attempt in attempts {
			match attempt.await? {
				Ok(_) => succeeded += 1,
				Err(error) => assert_eq!(
					error.downcast_ref::<ServerError>(),
					Some(&ServerError::InvalidPairingCode),
					"{error:#}"
				),
			}
		}
		assert_eq!(succeeded, 1, "round {round}");
		assert_eq!(Store::open(&database)?.devices()?.len(), round + 1);
	}
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unreachable_server_and_bad_addresses_are_reported() -> Result<()> {
	let port = std::net::TcpListener::bind("127.0.0.1:0")?
		.local_addr()?
		.port();
	blocking(move || {
		let address = ServerAddress::new("127.0.0.1", port, None)?;
		assert_eq!(
			kind(address.master_password_set()),
			ServerError::Unreachable
		);
		assert_eq!(
			kind(address.pair("code".into(), "device".into())),
			ServerError::Unreachable
		);
		Ok(())
	})
	.await?;
	for host in [
		"",
		"  ",
		"https://host",
		"host/path",
		"user@host",
		"host:80",
		"a b",
		"host?x",
	] {
		assert!(ServerAddress::new(host, 443, None).is_err(), "{host:?}");
	}
	assert!(ServerAddress::new("host", 0, None).is_err());
	assert_eq!(
		ServerAddress::new(" Example.COM ", 8080, None)?.url(),
		"https://example.com:8080/"
	);
	assert_eq!(
		ServerAddress::new("::1", 8080, None)?.url(),
		"https://[::1]:8080/"
	);
	assert_eq!(
		ServerAddress::new("[::1]", 8080, None)?.url(),
		"https://[::1]:8080/"
	);
	Ok(())
}
