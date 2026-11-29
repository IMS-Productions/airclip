mod common;

use airclip_core::{Changes, ClipboardEvent, Core, Pairing, SyncStatus};
use airclip_protocol::{Mutation, Operation, ServerMessage, SyncError};
use airclip_server::Store;
use anyhow::Result;
use axum::{
	Router,
	extract::{
		State,
		ws::{Message as AxumMessage, WebSocketUpgrade},
	},
	http::HeaderMap,
	routing::get,
};
use common::TlsServer;
use futures_util::{SinkExt, StreamExt};
use std::{
	sync::{
		Arc,
		atomic::{AtomicBool, Ordering},
	},
	time::{Duration, Instant},
};
use tokio_tungstenite::{
	Connector,
	tungstenite::{Message, client::IntoClientRequest},
};
use uuid::Uuid;

type Socket =
	tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn paired(server: &TlsServer, store: &Store, name: &str) -> Result<Pairing> {
	let code = store.pairing_code()?;
	let url = server.url.clone();
	let pem = server.pem.clone();
	let name = name.to_string();
	tokio::task::spawn_blocking(move || airclip_core::pair(&url, code, name, Some(pem))).await?
}

async fn wait(mut condition: impl FnMut() -> bool) {
	let deadline = Instant::now() + Duration::from_secs(20);
	while !condition() {
		assert!(Instant::now() < deadline, "integration condition timed out");
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
}

async fn connect(config: &Pairing) -> Result<Socket> {
	let url = config.server_url.replacen("https:", "wss:", 1) + "sync";
	let mut request = url.into_client_request()?;
	request.headers_mut().insert(
		"authorization",
		format!("Bearer {}", config.device_token).parse()?,
	);
	let mut roots = rustls::RootCertStore::empty();
	for certificate in
		rustls_pemfile::certs(&mut config.trusted_ca_pem.as_ref().unwrap().as_bytes())
	{
		roots.add(certificate?)?;
	}
	let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
		rustls::crypto::ring::default_provider(),
	))
	.with_safe_default_protocol_versions()?
	.with_root_certificates(roots)
	.with_no_client_auth();
	let (socket, _) = tokio_tungstenite::connect_async_tls_with_config(
		request,
		None,
		false,
		Some(Connector::Rustls(Arc::new(tls))),
	)
	.await?;
	Ok(socket)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_real_cores_offline_restart_delete_and_revoke() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let database = directory.path().join("server.sqlite");
	let store = Arc::new(Store::open(&database)?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let first_config = paired(&server, &store, "Windows").await?;
	let second_config = paired(&server, &store, "iPhone").await?;
	let first_path = directory.path().join("first");
	let first = Core::open(&first_path, Some(first_config.clone()))?;
	let id = first.capture("one".into())?.unwrap();
	first.capture("two".into())?;
	first.capture("three".into())?;
	drop(first);
	let first = Core::open(&first_path, None)?;
	let second = Core::open(directory.path().join("second"), Some(second_config))?;
	let first_sync = first.start_sync()?;
	assert!(first.start_sync().is_err());
	let second_sync = second.start_sync()?;
	wait(|| first.pending_count().unwrap() == 0 && second.history().unwrap().len() == 3).await;
	assert_eq!(second.pending_count()?, 0);
	let mut clipboard = String::new();
	let mut own_write = None;
	second.copy_to(id, |text, marker| {
		clipboard = text.into();
		own_write = Some(marker);
		Ok(Some(1))
	})?;
	assert_eq!(clipboard, "one");
	assert_eq!(
		second.observe(
			clipboard,
			ClipboardEvent {
				write: own_write,
				revision: Some(1)
			}
		)?,
		None
	);
	assert_eq!(second.pending_count()?, 0);
	second.delete(id)?;
	wait(|| second.pending_count().unwrap() == 0 && first.history().unwrap().len() == 2).await;
	assert!(first.history()?.iter().all(|clip| clip.id != id));
	let revoked_id = first.device_id()?.to_string();
	// A separate connection is how the CLI revokes a device while the daemon is running.
	Store::open(&database)?.revoke(&revoked_id)?;
	wait(|| first_sync.status() == SyncStatus::Unauthorized).await;
	assert!(connect(&first_config).await.is_err());
	first.capture("must stay offline".into())?;
	assert_eq!(first.pending_count()?, 1);
	assert_eq!(second.history()?.len(), 2);
	first_sync.shutdown()?;
	first.set_settings(serde_json::json!({"theme":"dark"}))?;
	let cursor = first.cursor()?;
	let pending_db = rusqlite::Connection::open(first_path.join("history.sqlite"))?;
	let before: String =
		pending_db.query_row("SELECT payload FROM outbox", [], |row| row.get(0))?;
	let code = store.pairing_code()?;
	let repair_core = first.clone();
	tokio::task::spawn_blocking(move || repair_core.repair(code, "re-paired Windows".into()))
		.await??;
	assert_ne!(first.device_id()?.to_string(), revoked_id);
	drop(first);
	let first = Core::open(&first_path, None)?;
	assert_eq!(first.cursor()?, cursor);
	assert_eq!(first.settings()?, serde_json::json!({"theme":"dark"}));
	let after: String = pending_db.query_row("SELECT payload FROM outbox", [], |row| row.get(0))?;
	assert_eq!(before, after);
	let first_sync = first.start_sync()?;
	wait(|| first.pending_count().unwrap() == 0 && second.history().unwrap().len() == 3).await;
	assert!(first.rejections()?.is_empty());
	first_sync.shutdown()?;
	second_sync.shutdown()?;
	Ok(())
}

#[derive(Clone)]
struct FaultProxy {
	upstream: Pairing,
	drop_ack: Arc<AtomicBool>,
	replay_gate: Option<Arc<AtomicBool>>,
}

async fn proxy(
	State(proxy): State<FaultProxy>,
	headers: HeaderMap,
	ws: WebSocketUpgrade,
) -> axum::response::Response {
	use axum::response::IntoResponse;
	if headers
		.get("authorization")
		.and_then(|header| header.to_str().ok())
		!= Some(format!("Bearer {}", proxy.upstream.device_token).as_str())
	{
		return axum::http::StatusCode::UNAUTHORIZED.into_response();
	}
	ws.on_upgrade(move |mut downstream| async move {
		let Ok(mut upstream) = connect(&proxy.upstream).await else { return; };
		loop {
			tokio::select! {
				message = downstream.recv() => match message {
					Some(Ok(AxumMessage::Text(text))) => { if upstream.send(Message::Text(text.to_string().into())).await.is_err() { return; } },
					Some(Ok(AxumMessage::Ping(data))) => { if downstream.send(AxumMessage::Pong(data)).await.is_err() { return; } },
					_ => return,
				},
				message = upstream.next() => match message {
					Some(Ok(Message::Text(text))) => {
						if matches!(serde_json::from_str::<ServerMessage>(&text), Ok(ServerMessage::Ack { .. })) && proxy.drop_ack.swap(false, Ordering::SeqCst) { return; }
						if downstream.send(AxumMessage::Text(text.to_string().into())).await.is_err() { return; }
						if matches!(serde_json::from_str::<ServerMessage>(&text), Ok(ServerMessage::Change { .. })) && let Some(gate) = &proxy.replay_gate {
								while !gate.load(Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(10)).await; }
						}
					},
					_ => return,
				},
			}
		}
	}).into_response()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_ack_after_commit_retries_without_duplicate() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let upstream = paired(&server, &store, "sender").await?;
	let receiver = Core::open(
		directory.path().join("receiver"),
		Some(paired(&server, &store, "receiver").await?),
	)?;
	let drop_ack = Arc::new(AtomicBool::new(true));
	let proxy = TlsServer::start(
		Router::new()
			.route("/sync", get(proxy))
			.with_state(FaultProxy {
				upstream: upstream.clone(),
				drop_ack: drop_ack.clone(),
				replay_gate: None,
			}),
	)
	.await?;
	let mut config = upstream;
	config.server_url = proxy.url.clone();
	config.trusted_ca_pem = Some(proxy.pem.clone());
	let sender = Core::open(directory.path().join("sender"), Some(config))?;
	sender.capture("survives lost acknowledgment".into())?;
	let receiver_sync = receiver.start_sync()?;
	let sender_sync = sender.start_sync()?;
	wait(|| !drop_ack.load(Ordering::SeqCst)).await;
	wait(|| sender.pending_count().unwrap() == 0 && receiver.history().unwrap().len() == 1).await;
	assert_eq!(store.changes(0)?.len(), 1);
	assert_eq!(sender.history()?.len(), 1);
	sender_sync.shutdown()?;
	receiver_sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_write_across_replay_boundary_has_no_gap() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let writer_config = paired(&server, &store, "writer").await?;
	let writer_id = writer_config.device_id.to_string();
	for index in 0..300 {
		store.commit(
			&writer_id,
			&Mutation {
				id: Uuid::new_v4(),
				operation: Operation::add(Uuid::new_v4(), format!("replay {index}")),
			},
		)?;
	}
	let mut replay_config = paired(&server, &store, "replaying").await?;
	let gate = Arc::new(AtomicBool::new(false));
	let proxy = TlsServer::start(
		Router::new()
			.route("/sync", get(proxy))
			.with_state(FaultProxy {
				upstream: replay_config.clone(),
				drop_ack: Arc::new(AtomicBool::new(false)),
				replay_gate: Some(gate.clone()),
			}),
	)
	.await?;
	replay_config.server_url = proxy.url.clone();
	replay_config.trusted_ca_pem = Some(proxy.pem.clone());
	let replay = Core::open(directory.path().join("replay"), Some(replay_config))?;
	replay.capture("queued until Ready".into())?;
	let replay_sync = replay.start_sync()?;
	wait(|| replay.cursor().unwrap() == 1).await;
	assert_eq!(replay_sync.status(), SyncStatus::Replaying);
	assert_eq!(replay.pending_count()?, 1);
	let writer = Core::open(directory.path().join("writer"), Some(writer_config))?;
	writer.capture("concurrent".into())?;
	let sync = writer.start_sync()?;
	wait(|| !store.changes(300).unwrap().is_empty()).await;
	assert_eq!(replay.cursor()?, 1);
	assert_eq!(store.latest_sequence()?, 301);
	gate.store(true, Ordering::SeqCst);
	wait(|| replay.cursor().unwrap() == 302 && replay.pending_count().unwrap() == 0).await;
	assert_eq!(replay_sync.status(), SyncStatus::Ready);
	assert_eq!(replay.history()?.len(), 302);
	assert_eq!(
		replay.history()?[0].content.text(),
		Some("queued until Ready")
	);
	wait(|| writer.pending_count().unwrap() == 0).await;
	sync.shutdown()?;
	replay_sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn permanent_rejection_survives_restart_without_blocking_valid_uploads() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let config = paired(&server, &store, "client").await?;
	let core_path = directory.path().join("client");
	let core = Core::open(&core_path, Some(config.clone()))?;
	let conflicting_id = core.capture("local recovery copy".into())?.unwrap();
	let valid_id = core.capture("valid upload".into())?.unwrap();
	store.commit(
		&config.device_id.to_string(),
		&Mutation {
			id: Uuid::new_v4(),
			operation: Operation::add(conflicting_id, "already registered"),
		},
	)?;
	let sync = core.start_sync()?;
	wait(|| {
		core.rejections().unwrap().len() == 1
			&& store.latest_sequence().unwrap() == 2
			&& core.cursor().unwrap() == 2
	})
	.await;
	let rejection = core.rejections()?.remove(0);
	assert_eq!(rejection.clip_id, conflicting_id);
	assert_eq!(rejection.reason, SyncError::ClipIdConflict);
	assert_eq!(core.pending_count()?, 1);
	assert!(store.changes(0)?.iter().any(|change| matches!(change.mutation.operation, Operation::Add { clip_id, .. } if clip_id == valid_id)));
	sync.shutdown()?;
	drop(core);
	let core = Core::open(&core_path, None)?;
	assert_eq!(core.rejections()?, vec![rejection.clone()]);
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == conflicting_id
				&& clip.content.text() == Some("already registered"))
	);
	let sync = core.start_sync()?;
	core.capture("still progresses after restart".into())?;
	wait(|| store.latest_sequence().unwrap() == 3 && core.cursor().unwrap() == 3).await;
	assert_eq!(core.pending_count()?, 1);
	core.retry_rejected(rejection.mutation_id)?;
	wait(|| core.rejections().unwrap().len() == 1).await;
	assert_eq!(core.rejections()?[0].mutation_id, rejection.mutation_id);
	let recovered = core.discard_rejected(rejection.mutation_id)?.unwrap();
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == recovered && clip.content.text() == Some("local recovery copy"))
	);
	sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transient_commit_failure_retries_the_same_mutation() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let database = directory.path().join("server.sqlite");
	let store = Arc::new(Store::open(&database)?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let config = paired(&server, &store, "client").await?;
	let path = directory.path().join("client");
	let core = Core::open(&path, Some(config))?;
	core.capture("retry transient failure".into())?;
	let local_db = rusqlite::Connection::open(path.join("history.sqlite"))?;
	let before: String = local_db.query_row("SELECT payload FROM outbox", [], |row| row.get(0))?;
	let server_db = rusqlite::Connection::open(database)?;
	server_db.execute_batch(
		"CREATE TRIGGER fail_commit BEFORE INSERT ON changes BEGIN SELECT RAISE(ABORT,'injected'); END;",
	)?;
	let sync = core.start_sync()?;
	wait(|| matches!(sync.status(), SyncStatus::Retrying { .. })).await;
	assert_eq!(core.pending_count()?, 1);
	assert!(core.rejections()?.is_empty());
	assert_eq!(store.latest_sequence()?, 0);
	server_db.execute_batch("DROP TRIGGER fail_commit;")?;
	wait(|| core.pending_count().unwrap() == 0 && core.cursor().unwrap() == 1).await;
	assert_eq!(
		store.changes(0)?[0].mutation,
		serde_json::from_str::<Mutation>(&before)?
	);
	sync.shutdown()?;
	Ok(())
}

#[derive(Clone, Default)]
struct SilentPeer {
	reject: Arc<AtomicBool>,
	connections: Arc<std::sync::atomic::AtomicUsize>,
	probes: Arc<std::sync::atomic::AtomicUsize>,
}

async fn silent_peer(
	State(peer): State<SilentPeer>,
	ws: WebSocketUpgrade,
) -> axum::response::Response {
	use axum::response::IntoResponse;
	if peer.reject.load(Ordering::SeqCst) {
		return axum::http::StatusCode::SERVICE_UNAVAILABLE.into_response();
	}
	ws.on_upgrade(move |mut socket| async move {
		let Some(Ok(AxumMessage::Text(text))) = socket.recv().await else {
			return;
		};
		if !matches!(
			serde_json::from_str::<airclip_protocol::ClientMessage>(&text),
			Ok(airclip_protocol::ClientMessage::Resume { after: 0 })
		) {
			return;
		}
		if socket
			.send(AxumMessage::Text(
				serde_json::to_string(&ServerMessage::Ready { through: 0 })
					.unwrap()
					.into(),
			))
			.await
			.is_err()
		{
			return;
		}
		peer.connections.fetch_add(1, Ordering::SeqCst);
		if let Some(Ok(AxumMessage::Ping(_))) = socket.recv().await {
			peer.probes.fetch_add(1, Ordering::SeqCst);
			// Do not flush tungstenite's automatically queued pong.
			std::future::pending::<()>().await;
		}
	})
	.into_response()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unresponsive_peer_deadline_cancellation_backoff_and_restart() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let peer = SilentPeer::default();
	peer.reject.store(true, Ordering::SeqCst);
	let server = TlsServer::start(
		Router::new()
			.route("/sync", get(silent_peer))
			.with_state(peer.clone()),
	)
	.await?;
	let core = Core::open(
		directory.path(),
		Some(Pairing {
			server_url: server.url.clone(),
			device_id: Uuid::new_v4(),
			device_token: "ab".repeat(32),
			trusted_ca_pem: Some(server.pem.clone()),
		}),
	)?;
	let sync = core.start_sync()?;
	wait(|| matches!(sync.status(), SyncStatus::Retrying { .. })).await;
	let start = Instant::now();
	sync.shutdown()?;
	assert!(start.elapsed() < Duration::from_secs(2));
	peer.reject.store(false, Ordering::SeqCst);
	let sync = core.start_sync()?;
	wait(|| sync.status() == SyncStatus::Ready).await;
	let start = Instant::now();
	drop(sync);
	assert!(start.elapsed() < Duration::from_millis(100));
	let initial_connections = peer.connections.load(Ordering::SeqCst);
	let sync = loop {
		match core.start_sync() {
			Ok(sync) => break sync,
			Err(_) => {
				assert!(start.elapsed() < Duration::from_secs(2));
				tokio::time::sleep(Duration::from_millis(10)).await;
			}
		}
	};
	wait(|| peer.connections.load(Ordering::SeqCst) > initial_connections).await;
	let connections = peer.connections.load(Ordering::SeqCst);
	let deadline = Instant::now() + Duration::from_secs(40);
	while peer.connections.load(Ordering::SeqCst) == connections {
		assert!(
			Instant::now() < deadline,
			"heartbeat did not reconnect an unresponsive peer"
		);
		tokio::time::sleep(Duration::from_millis(20)).await;
	}
	assert_eq!(peer.probes.load(Ordering::SeqCst), 1);
	let start = Instant::now();
	sync.shutdown()?;
	assert!(start.elapsed() < Duration::from_secs(2));
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repair_retries_an_old_committed_mutation_without_duplication() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let config = paired(&server, &store, "old device").await?;
	let path = directory.path().join("client");
	let core = Core::open(&path, Some(config.clone()))?;
	core.capture("committed but unacknowledged".into())?;
	core.capture("never sent before repair".into())?;
	let db = rusqlite::Connection::open(path.join("history.sqlite"))?;
	let payloads = db
		.prepare("SELECT payload FROM outbox ORDER BY position")?
		.query_map([], |row| row.get::<_, String>(0))?
		.collect::<rusqlite::Result<Vec<_>>>()?;
	let old: Mutation = serde_json::from_str(&payloads[0])?;
	store.commit(&config.device_id.to_string(), &old)?;
	store.revoke(&config.device_id.to_string())?;
	let sync = core.start_sync()?;
	wait(|| sync.status() == SyncStatus::Unauthorized).await;
	sync.shutdown()?;
	let repair_core = core.clone();
	let code = store.pairing_code()?;
	tokio::task::spawn_blocking(move || repair_core.repair(code, "replacement device".into()))
		.await??;
	let sync = core.start_sync()?;
	wait(|| core.pending_count().unwrap() == 0 && core.cursor().unwrap() == 2).await;
	assert_eq!(store.latest_sequence()?, 2);
	assert!(core.rejections()?.is_empty());
	assert_eq!(
		store
			.changes(0)?
			.iter()
			.map(|change| change.mutation.id)
			.collect::<Vec<_>>(),
		payloads
			.iter()
			.map(|payload| serde_json::from_str::<Mutation>(payload).unwrap().id)
			.collect::<Vec<_>>()
	);
	sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preferences_and_redirects_cannot_redirect_the_device_token() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let trap_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
	let hit_counter = trap_hits.clone();
	let trap = TlsServer::start(Router::new().route(
		"/sync",
		get(move || {
			let hits = hit_counter.clone();
			async move {
				hits.fetch_add(1, Ordering::SeqCst);
				axum::http::StatusCode::UNAUTHORIZED
			}
		}),
	))
	.await?;
	let destination = trap.url.replacen("https:", "wss:", 1) + "sync";
	let paired_server = TlsServer::start(Router::new().route(
		"/sync",
		get(move || {
			let destination = destination.clone();
			async move { axum::response::Redirect::temporary(&destination) }
		}),
	))
	.await?;
	let core = Core::open(
		directory.path(),
		Some(Pairing {
			server_url: paired_server.url.clone(),
			device_id: Uuid::new_v4(),
			device_token: "cd".repeat(32),
			trusted_ca_pem: Some(format!("{}{}", paired_server.pem, trap.pem)),
		}),
	)?;
	core.set_settings(serde_json::json!({"server_url":trap.url,"device_token":"inert setting"}))?;
	let sync = core.start_sync()?;
	wait(|| matches!(sync.status(), SyncStatus::Retrying { .. })).await;
	sync.shutdown()?;
	assert_eq!(trap_hits.load(Ordering::SeqCst), 0);
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejected_delete_recovers_text_and_does_not_block_a_valid_upload() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let config = paired(&server, &store, "client").await?;
	let path = directory.path().join("client");
	let core = Core::open(&path, Some(config.clone()))?;
	let clip_id = core.capture("recover rejected deletion".into())?.unwrap();
	core.delete(clip_id)?;
	let valid_id = core
		.capture("valid upload behind deletion".into())?
		.unwrap();
	let db = rusqlite::Connection::open(path.join("history.sqlite"))?;
	let payload: String = db.query_row(
		"SELECT payload FROM outbox WHERE kind='delete'",
		[],
		|row| row.get(0),
	)?;
	let deletion: Mutation = serde_json::from_str(&payload)?;
	store.commit(
		&config.device_id.to_string(),
		&Mutation {
			id: deletion.id,
			operation: Operation::add(Uuid::new_v4(), "previous mutation with this ID"),
		},
	)?;
	let sync = core.start_sync()?;
	wait(|| {
		core.cursor().unwrap() == 3
			&& core.rejections().unwrap().len() == 1
			&& core.pending_count().unwrap() == 1
	})
	.await;
	assert_eq!(core.rejections()?[0].reason, SyncError::MutationIdConflict);
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == clip_id
				&& clip.content.text() == Some("recover rejected deletion"))
	);
	assert!(store.changes(0)?.iter().any(|change| matches!(change.mutation.operation, Operation::Add { clip_id, .. } if clip_id == valid_id)));
	assert!(
		!store
			.changes(0)?
			.iter()
			.any(|change| matches!(change.mutation.operation, Operation::Delete { .. }))
	);
	core.discard_rejected(deletion.id)?;
	assert_eq!(core.pending_count()?, 0);
	sync.shutdown()?;
	drop(core);
	let core = Core::open(&path, None)?;
	assert!(core.rejections()?.is_empty());
	assert!(
		core.history()?
			.iter()
			.any(|clip| clip.id == clip_id
				&& clip.content.text() == Some("recover rejected deletion"))
	);
	Ok(())
}

#[derive(Clone)]
struct StalledReplay {
	change: airclip_protocol::Change,
	uploads: Arc<std::sync::atomic::AtomicUsize>,
}

async fn stalled_replay(
	State(peer): State<StalledReplay>,
	ws: WebSocketUpgrade,
) -> axum::response::Response {
	use axum::response::IntoResponse;
	ws.on_upgrade(move |mut socket| async move {
		let Some(Ok(AxumMessage::Text(_))) = socket.recv().await else { return; };
		let mut tick = tokio::time::interval(Duration::from_millis(50));
		loop {
			tokio::select! {
				_ = tick.tick() => {
					let text = serde_json::to_string(&ServerMessage::Change { change: peer.change.clone() }).unwrap();
					if socket.send(AxumMessage::Text(text.into())).await.is_err() { return; }
				},
				message = socket.recv() => match message {
					Some(Ok(AxumMessage::Text(text))) => {
						if matches!(serde_json::from_str::<airclip_protocol::ClientMessage>(&text), Ok(airclip_protocol::ClientMessage::Mutate { .. })) { peer.uploads.fetch_add(1, Ordering::SeqCst); }
					},
					Some(Ok(AxumMessage::Ping(data))) => { if socket.send(AxumMessage::Pong(data)).await.is_err() { return; } },
					_ => return,
				}
			}
		}
	}).into_response()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_changes_do_not_extend_a_replay_that_never_reaches_ready() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let peer = StalledReplay {
		change: airclip_protocol::Change {
			sequence: 1,
			mutation: Mutation {
				id: Uuid::new_v4(),
				operation: Operation::add(Uuid::new_v4(), "replayed once"),
			},
			device: None,
		},
		uploads: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
	};
	let server = TlsServer::start(
		Router::new()
			.route("/sync", get(stalled_replay))
			.with_state(peer.clone()),
	)
	.await?;
	let core = Core::open(
		directory.path(),
		Some(Pairing {
			server_url: server.url.clone(),
			device_id: Uuid::new_v4(),
			device_token: "ef".repeat(32),
			trusted_ca_pem: Some(server.pem.clone()),
		}),
	)?;
	core.capture("waits for Ready".into())?;
	let sync = core.start_sync()?;
	wait(|| core.cursor().unwrap() == 1).await;
	let start = Instant::now();
	loop {
		if let SyncStatus::Retrying { reason } = sync.status() {
			assert!(
				reason.contains("replay stalled"),
				"unexpected retry reason: {reason}"
			);
			break;
		}
		assert!(
			start.elapsed() < Duration::from_secs(38),
			"duplicate replay never hit its stall deadline: {:?}",
			sync.status()
		);
		tokio::time::sleep(Duration::from_millis(10)).await;
	}
	assert!(start.elapsed() >= Duration::from_secs(29));
	assert_eq!(core.cursor()?, 1);
	assert_eq!(core.pending_count()?, 1);
	assert_eq!(peer.uploads.load(Ordering::SeqCst), 0);
	sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multi_batch_replay_is_not_paced_by_the_poll_tick() -> Result<()> {
	const BATCHES: usize = 40;
	let total = airclip_protocol::REPLAY_BATCH * BATCHES + 1;
	let directory = tempfile::tempdir()?;
	let database = directory.path().join("server.sqlite");
	let store = Arc::new(Store::open(&database)?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let config = paired(&server, &store, "reader").await?;
	let mut db = rusqlite::Connection::open(&database)?;
	let tx = db.transaction()?;
	for _ in 0..total {
		let mutation = Mutation {
			id: Uuid::new_v4(),
			operation: Operation::Delete {
				clip_id: Uuid::new_v4(),
			},
		};
		tx.execute(
			"INSERT INTO changes(device,mutation_id,payload) VALUES('seed',?,?)",
			[mutation.id.to_string(), serde_json::to_string(&mutation)?],
		)?;
	}
	tx.commit()?;

	let mut socket = connect(&config).await?;
	let start = Instant::now();
	let resume = serde_json::to_string(&airclip_protocol::ClientMessage::Resume { after: 0 })?;
	socket.send(Message::Text(resume.into())).await?;
	let mut received = 0;
	loop {
		let Some(message) = socket.next().await else {
			anyhow::bail!("closed before Ready");
		};
		let Message::Text(text) = message? else {
			continue;
		};
		match serde_json::from_str(&text)? {
			ServerMessage::Change { change } => {
				received += 1;
				assert_eq!(change.sequence, received as u64);
			}
			ServerMessage::Ready { through } => {
				assert_eq!(through, total as u64);
				break;
			}
			_ => anyhow::bail!("unexpected message"),
		}
	}
	assert_eq!(received, total);
	// Waiting one 250 ms tick per batch would take at least ten seconds.
	assert!(
		start.elapsed() < Duration::from_secs(6),
		"{:?}",
		start.elapsed()
	);
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replaced_database_is_refused_until_explicitly_accepted() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let old = Arc::new(Store::open(directory.path().join("old.sqlite"))?);
	let mut server = TlsServer::start(airclip_server::router(old.clone())).await?;
	let path = directory.path().join("client");
	let core = Core::open(&path, Some(paired(&server, &old, "client").await?))?;
	core.capture("from the old server".into())?;
	let sync = core.start_sync()?;
	wait(|| core.cursor().unwrap() == 1 && core.pending_count().unwrap() == 0).await;
	sync.shutdown()?;
	core.capture("not yet sent".into())?;

	// The replacement has already grown past the saved cursor.
	let new = Arc::new(Store::open(directory.path().join("new.sqlite"))?);
	server.replace(airclip_server::router(new.clone())).await?;
	let writer = paired(&server, &new, "writer").await?.device_id.to_string();
	for text in ["new one", "new two", "new three"] {
		new.commit(
			&writer,
			&Mutation {
				id: Uuid::new_v4(),
				operation: Operation::add(Uuid::new_v4(), text),
			},
		)?;
	}
	let code = new.pairing_code()?;
	let repairing = core.clone();
	tokio::task::spawn_blocking(move || repairing.repair(code, "client".into())).await??;
	let before = core.history()?;
	let sync = core.start_sync()?;
	wait(|| sync.status() == SyncStatus::StreamChanged).await;
	sync.shutdown()?;
	assert_eq!(core.cursor()?, 1);
	assert_eq!(core.history()?, before);
	assert_eq!(core.pending_count()?, 1);
	assert_eq!(new.latest_sequence()?, 3);

	core.accept_new_stream()?;
	let sync = core.start_sync()?;
	assert!(core.accept_new_stream().is_err());
	wait(|| core.cursor().unwrap() == 4 && core.pending_count().unwrap() == 0).await;
	assert_eq!(sync.status(), SyncStatus::Ready);
	let texts: Vec<_> = core
		.history()?
		.into_iter()
		.map(|clip| clip.content.text().unwrap().to_owned())
		.collect();
	assert_eq!(
		texts,
		[
			"not yet sent",
			"new three",
			"new two",
			"new one",
			"from the old server"
		]
	);
	sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn names_devices_and_locks_reach_another_device() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let first_config = paired(&server, &store, "Desktop").await?;
	let second_config = paired(&server, &store, "Laptop").await?;
	let second_path = directory.path().join("second");
	let first = Core::open(directory.path().join("first"), Some(first_config))?;
	let second = Core::open(&second_path, Some(second_config))?;
	let first_sync = first.start_sync()?;
	let second_sync = second.start_sync()?;
	let id = first
		.capture("correct-horse-battery-staple".into())?
		.unwrap();
	first.rename(id, "Door code")?;
	wait(|| {
		second.history().unwrap().first().is_some_and(|clip| {
			clip.name.as_deref() == Some("Door code")
				&& clip.device.as_deref() == Some("Desktop")
				&& clip.added_at.is_some()
		})
	})
	.await;
	first.lock_entry(id, "pw")?;
	wait(|| second.history().unwrap()[0].content.text().is_none()).await;
	assert_eq!(
		second.unlock_text(id, "pw")?,
		"correct-horse-battery-staple"
	);
	for entry in std::fs::read_dir(&second_path)? {
		let file = entry?.path();
		if file
			.file_name()
			.is_some_and(|name| name == "history.sqlite" || name == "history.sqlite-wal")
		{
			assert!(
				!std::fs::read(&file)?
					.windows(13)
					.any(|window| window == b"correct-horse"),
				"{file:?} still holds the plaintext"
			);
		}
	}

	// The server keeps the entry, and only in its sealed form.
	let mut additions = 0;
	for change in store.changes(0)? {
		if let Operation::Add {
			clip_id, content, ..
		} = change.mutation.operation
		{
			assert_eq!(clip_id, id);
			assert!(content.text().is_none());
			additions += 1;
		}
	}
	assert_eq!(additions, 1);

	// A device paired after the lock still receives the entry and can open it.
	let third_config = paired(&server, &store, "Tablet").await?;
	let third = Core::open(directory.path().join("third"), Some(third_config))?;
	let third_sync = third.start_sync()?;
	wait(|| {
		third.history().unwrap().first().is_some_and(|clip| {
			clip.id == id
				&& clip.content.text().is_none()
				&& clip.name.as_deref() == Some("Door code")
		})
	})
	.await;
	assert_eq!(third.unlock_text(id, "pw")?, "correct-horse-battery-staple");
	third_sync.shutdown()?;
	first_sync.shutdown()?;
	second_sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn connected_devices_hear_of_a_new_pairing_once() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let first_config = paired(&server, &store, "Desktop").await?;
	let second_config = paired(&server, &store, "Laptop").await?;
	let first = Core::open(directory.path().join("first"), Some(first_config))?;
	let second = Core::open(directory.path().join("second"), Some(second_config))?;
	let first_sync = first.start_sync()?;
	let second_sync = second.start_sync()?;
	wait(|| first_sync.status() == SyncStatus::Ready && second_sync.status() == SyncStatus::Ready)
		.await;
	assert!(first_sync.take_paired_devices().is_empty());

	let third_config = paired(&server, &store, "Tablet").await?;
	for sync in [&first_sync, &second_sync] {
		let mut heard = Vec::new();
		wait(|| {
			heard.extend(sync.take_paired_devices());
			!heard.is_empty()
		})
		.await;
		assert_eq!(heard, ["Tablet"]);
	}

	// Neither the new device nor a reconnecting one is told about it afterwards.
	let third = Core::open(directory.path().join("third"), Some(third_config))?;
	let third_sync = third.start_sync()?;
	first_sync.shutdown()?;
	let first_sync = first.start_sync()?;
	wait(|| first_sync.status() == SyncStatus::Ready && third_sync.status() == SyncStatus::Ready)
		.await;
	// Longer than the server's delivery tick.
	tokio::time::sleep(Duration::from_millis(600)).await;
	assert!(first_sync.take_paired_devices().is_empty());
	assert!(second_sync.take_paired_devices().is_empty());
	assert!(third_sync.take_paired_devices().is_empty());

	third_sync.shutdown()?;
	first_sync.shutdown()?;
	second_sync.shutdown()?;
	Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn new_and_deleted_entries_are_reported_once_and_own_uploads_are_not() -> Result<()> {
	let directory = tempfile::tempdir()?;
	let store = Arc::new(Store::open(directory.path().join("server.sqlite"))?);
	let server = TlsServer::start(airclip_server::router(store.clone())).await?;
	let first_config = paired(&server, &store, "Desktop").await?;
	let second_config = paired(&server, &store, "Laptop").await?;
	let third_config = paired(&server, &store, "Tablet").await?;
	let first = Core::open(directory.path().join("first"), Some(first_config))?;
	let second = Core::open(directory.path().join("second"), Some(second_config))?;
	let first_sync = first.start_sync()?;
	let second_sync = second.start_sync()?;
	wait(|| first_sync.status() == SyncStatus::Ready && second_sync.status() == SyncStatus::Ready)
		.await;

	let id = first.capture("from the desktop".into())?.unwrap();
	let mut heard = Changes::default();
	wait(|| {
		heard = second_sync.take_changes();
		heard != Changes::default()
	})
	.await;
	assert_eq!(
		heard,
		Changes {
			added: true,
			deleted: false
		}
	);
	wait(|| first.pending_count().unwrap() == 0 && first.cursor().unwrap() == 1).await;
	assert_eq!(first_sync.take_changes(), Changes::default());

	// The device that asked for the delete hears of it too, once the server has done it.
	first.delete(id)?;
	let deleted = Changes {
		added: false,
		deleted: true,
	};
	for (core, sync) in [(&first, &first_sync), (&second, &second_sync)] {
		let mut heard = Changes::default();
		wait(|| {
			heard = sync.take_changes();
			heard != Changes::default()
		})
		.await;
		assert_eq!(heard, deleted);
		wait(|| core.cursor().unwrap() == 2 && core.pending_count().unwrap() == 0).await;
		assert_eq!(sync.take_changes(), Changes::default());
	}

	// A first download is all news, so none of it is reported.
	first.capture("already there".into())?;
	wait(|| store.latest_sequence().unwrap() == 3).await;
	let third = Core::open(directory.path().join("third"), Some(third_config))?;
	let third_sync = third.start_sync()?;
	wait(|| third_sync.status() == SyncStatus::Ready).await;
	assert_eq!(third_sync.take_changes(), Changes::default());

	// Whatever arrived while a device was away is reported when it comes back.
	third_sync.shutdown()?;
	first.capture("while away".into())?;
	wait(|| store.latest_sequence().unwrap() == 4).await;
	let third_sync = third.start_sync()?;
	wait(|| third_sync.status() == SyncStatus::Ready).await;
	assert!(third_sync.take_changes().added);

	third_sync.shutdown()?;
	first_sync.shutdown()?;
	second_sync.shutdown()?;
	Ok(())
}
