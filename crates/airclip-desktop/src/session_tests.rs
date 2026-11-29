use super::*;
use airclip_server::Store;
use std::{
	path::Path,
	sync::Arc,
	time::{Duration, Instant},
};

struct TlsServer {
	address: ServerAddress,
	directory: tempfile::TempDir,
	tls: axum_server::tls_rustls::RustlsConfig,
	task: tokio::task::JoinHandle<std::io::Result<()>>,
	runtime: tokio::runtime::Runtime,
}

type Task = tokio::task::JoinHandle<std::io::Result<()>>;

fn listen(
	runtime: &tokio::runtime::Runtime,
	listener: std::net::TcpListener,
	tls: axum_server::tls_rustls::RustlsConfig,
	database: &Path,
) -> Result<Task> {
	listener.set_nonblocking(true)?;
	let store = Arc::new(Store::open(database)?);
	let _guard = runtime.enter();
	let server = axum_server::from_tcp_rustls(listener, tls)?;
	Ok(tokio::spawn(
		server.serve(airclip_server::router(store).into_make_service()),
	))
}

impl TlsServer {
	/// The same address and certificate, with an empty database.
	fn wipe(&mut self) -> Result<()> {
		self.task.abort();
		let _ = self.runtime.block_on(&mut self.task);
		let url = self.address.url();
		let listener =
			std::net::TcpListener::bind(url.trim_start_matches("https://").trim_end_matches('/'))?;
		let database = self.directory.path().join("wiped.sqlite");
		self.task = listen(&self.runtime, listener, self.tls.clone(), &database)?;
		Ok(())
	}
}

fn serve() -> Result<TlsServer> {
	let _ = rustls::crypto::ring::default_provider().install_default();
	let runtime = tokio::runtime::Runtime::new()?;
	let directory = tempfile::tempdir()?;
	let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".into()])?;
	let pem = certified.cert.pem();
	let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
	let port = listener.local_addr()?.port();
	let tls = runtime.block_on(axum_server::tls_rustls::RustlsConfig::from_pem(
		pem.clone().into_bytes(),
		certified.key_pair.serialize_pem().into_bytes(),
	))?;
	let database = directory.path().join("server.sqlite");
	let task = listen(&runtime, listener, tls.clone(), &database)?;
	Ok(TlsServer {
		address: ServerAddress::new("127.0.0.1", port, Some(pem))?,
		directory,
		tls,
		task,
		runtime,
	})
}

fn wait_until_ready(core: &Core) -> Result<()> {
	let sync = core.start_sync()?;
	let deadline = Instant::now() + Duration::from_secs(20);
	// Retry reasons are transient, so keep them for the failure message.
	let mut seen = Vec::new();
	while sync.status() != SyncStatus::Ready {
		let status = sync.status();
		if seen.last() != Some(&status) {
			seen.push(status);
		}
		assert!(Instant::now() < deadline, "never ready: {seen:?}");
		std::thread::sleep(Duration::from_millis(20));
	}
	sync.shutdown()
}

#[test]
fn first_run_second_device_and_restart() -> Result<()> {
	let server = serve()?;
	let first = tempfile::tempdir()?;
	let second = tempfile::tempdir()?;
	assert!(open_saved(first.path())?.is_none());
	assert!(!server.address.master_password_set()?);

	let password = "a long master password";
	let admin = server.address.create_master_password(password)?.unwrap();
	let core = Core::open(first.path(), Some(pair_as_admin(&admin)?))?;
	wait_until_ready(&core)?;
	// Repeating setup with the same password recovers; a different one reports the conflict.
	assert!(server.address.create_master_password(password)?.is_some());
	assert!(
		server
			.address
			.create_master_password("someone else's password")?
			.is_none()
	);

	let issued = issue_code(admin)?;
	assert_eq!(issued.lifetime_seconds, 120);
	let code = format!("  {}\n", issued.code);
	let other = Core::open(second.path(), Some(pair_with_code(&server.address, &code)?))?;
	assert_ne!(other.device_id()?, core.device_id()?);
	wait_until_ready(&other)?;
	let reused = pair_with_code(&server.address, &code).err().unwrap();
	assert!(is_error(&reused, ServerError::InvalidPairingCode));

	let device = core.device_id()?;
	drop(core);
	let core = open_saved(first.path())?.unwrap();
	assert_eq!(core.device_id()?, device);
	assert_eq!(core.server_address()?.url(), server.address.url());
	wait_until_ready(&core)?;

	for entry in std::fs::read_dir(first.path())? {
		let contents = std::fs::read(entry?.path()).unwrap_or_default();
		for secret in [password, issued.code.as_str()] {
			assert!(
				!contents
					.windows(secret.len())
					.any(|window| window == secret.as_bytes())
			);
		}
	}
	Ok(())
}

#[test]
fn input_validation() {
	assert!(server_from_input("example.com", " 8080 ").is_ok());
	for port in ["", "0", "65536", "http", "-1"] {
		assert!(server_from_input("example.com", port).is_err(), "{port:?}");
	}
	assert_eq!(check_new_password("short", "short").unwrap_err().0, 0);
	assert_eq!(
		check_new_password("long enough", "long enougH")
			.unwrap_err()
			.0,
		1
	);
	assert!(check_new_password("long enough", "long enough").is_ok());
}

#[test]
fn reconnect_attempts_do_not_change_what_is_reported() {
	let retrying = SyncStatus::Retrying {
		reason: "refused".into(),
	};
	let lost = Connection::Connected.next(&retrying);
	assert_eq!(lost, Connection::Disconnected);
	assert_eq!(lost.next(&SyncStatus::Connecting), Connection::Disconnected);
	assert_eq!(lost.next(&SyncStatus::Replaying), Connection::Disconnected);
	assert_eq!(lost.next(&SyncStatus::Ready), Connection::Connected);
	assert!(!Connection::Connecting.worth_announcing());
}

#[test]
fn pausing_history_is_remembered_and_keeps_other_settings() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let pairing = Pairing {
		server_url: "https://localhost/".into(),
		device_id: Default::default(),
		device_token: "ab".repeat(32),
		trusted_ca_pem: None,
	};
	let core = Core::open(directory.path(), Some(pairing))?;
	assert!(!history_paused(&core)?);
	core.set_settings(serde_json::json!({"other": 1}))?;
	set_history_paused(&core, true)?;
	drop(core);
	let core = Core::open(directory.path(), None)?;
	assert!(history_paused(&core)?);
	assert_eq!(core.settings()?["other"], 1);
	// A hand-edited settings value that is not an object must not break the toggle.
	core.set_settings(serde_json::json!("nonsense"))?;
	set_history_paused(&core, true)?;
	assert!(history_paused(&core)?);
	Ok(())
}

/// Polls until `wanted`, returning every status reported on the way.
fn watch(sync: &mut Syncing, wanted: SyncStatus) -> Result<Vec<SyncStatus>> {
	let deadline = Instant::now() + Duration::from_secs(20);
	let mut seen = Vec::new();
	loop {
		let status = sync.poll()?;
		if seen.last() != Some(&status) {
			seen.push(status.clone());
		}
		if status == wanted {
			return Ok(seen);
		}
		assert!(Instant::now() < deadline, "never {wanted:?}: {seen:?}");
		std::thread::sleep(Duration::from_millis(20));
	}
}

#[test]
fn pairing_again_after_a_server_reset_keeps_history_and_resumes() -> Result<()> {
	let mut server = serve()?;
	let password = "a long master password";
	let admin = server.address.create_master_password(password)?.unwrap();
	let directory = tempfile::tempdir()?;
	let core = Core::open(directory.path(), Some(pair_as_admin(&admin)?))?;
	core.capture("before the reset".into())?;
	let mut sync = Syncing::start(&core)?;
	watch(&mut sync, SyncStatus::Ready)?;
	let deadline = Instant::now() + Duration::from_secs(20);
	while core.pending_count()? != 0 {
		assert!(Instant::now() < deadline, "never uploaded");
		std::thread::sleep(Duration::from_millis(20));
	}
	sync.stop()?;

	server.wipe()?;
	let mut sync = Syncing::start(&core)?;
	watch(&mut sync, SyncStatus::Unauthorized)?;
	sync.stop()?;

	let admin = server.address.create_master_password(password)?.unwrap();
	repair_as_admin(&core, &admin)?;
	let mut sync = Syncing::after_pairing(&core)?;
	let seen = watch(&mut sync, SyncStatus::Ready)?;
	assert!(!seen.contains(&SyncStatus::StreamChanged), "{seen:?}");
	let history = core.history()?;
	assert_eq!(history.len(), 1);
	assert_eq!(history[0].content.text(), Some("before the reset"));
	sync.stop()
}

#[test]
fn only_connections_that_pairing_can_fix_offer_it() {
	assert!(Connection::Unauthorized.needs_pairing());
	assert!(Connection::ServerReplaced.needs_pairing());
	for other in [
		Connection::Connecting,
		Connection::Connected,
		Connection::Disconnected,
		Connection::Failed,
		Connection::Stopped,
	] {
		assert!(!other.needs_pairing(), "{other:?}");
	}
}
