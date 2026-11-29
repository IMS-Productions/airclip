use crate::{Core, Pairing, storage, validate_url};
use airclip_protocol::{ClientMessage, MAX_FRAME_BYTES, STREAM_HEADER, ServerMessage, SyncError};
use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use std::{
	sync::{
		Arc, Mutex,
		atomic::{AtomicBool, Ordering},
	},
	thread::JoinHandle,
	time::Duration,
};
use tokio::{sync::watch, time::Instant};
use tokio_tungstenite::{
	Connector,
	tungstenite::{
		Error as WebSocketError, Message, client::IntoClientRequest, protocol::WebSocketConfig,
	},
};

type Socket =
	tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);
const HEARTBEAT_IDLE: Duration = Duration::from_secs(15);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(10);
const SUSTAINED_READY: Duration = Duration::from_secs(30);

#[derive(Debug)]
struct InvalidPairing(&'static str);

impl std::fmt::Display for InvalidPairing {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str(self.0)
	}
}

impl std::error::Error for InvalidPairing {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
	Connecting,
	Replaying,
	Ready,
	Retrying {
		reason: String,
	},
	Unauthorized,
	/// Nothing was applied or uploaded. See `Core::accept_new_stream`.
	StreamChanged,
	Failed {
		reason: String,
	},
	Stopped,
}

pub(crate) struct SyncSlot {
	active: Arc<AtomicBool>,
	status: Option<Arc<Mutex<SyncStatus>>>,
}

impl SyncSlot {
	pub(crate) fn acquire(active: Arc<AtomicBool>) -> Result<Self> {
		if active
			.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
			.is_err()
		{
			bail!("sync or re-pairing is already active");
		}
		Ok(Self {
			active,
			status: None,
		})
	}
}

impl Drop for SyncSlot {
	fn drop(&mut self) {
		if std::thread::panicking()
			&& let Some(status) = &self.status
		{
			set_status(
				status,
				SyncStatus::Failed {
					reason: "sync worker panicked".into(),
				},
			);
		}
		self.active.store(false, Ordering::Release);
	}
}

/// What happened to the history since it was last asked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
	/// An entry arrived that this device did not have.
	pub added: bool,
	/// The server deleted an entry, whichever device asked.
	pub deleted: bool,
}

/// What the worker has to tell its owner.
#[derive(Default)]
struct News {
	paired: Vec<String>,
	changes: Changes,
}

impl News {
	fn record(news: &Mutex<Self>, changes: Changes) {
		if let Ok(mut news) = news.lock() {
			news.changes.added |= changes.added;
			news.changes.deleted |= changes.deleted;
		}
	}
}

pub struct SyncHandle {
	stop: watch::Sender<bool>,
	thread: Option<JoinHandle<()>>,
	status: Arc<Mutex<SyncStatus>>,
	news: Arc<Mutex<News>>,
}

impl SyncHandle {
	pub fn status(&self) -> SyncStatus {
		self.status
			.lock()
			.map(|status| status.clone())
			.unwrap_or(SyncStatus::Failed {
				reason: "sync status lock poisoned".into(),
			})
	}

	/// Names of devices paired with the server while this one was connected, each returned once.
	pub fn take_paired_devices(&self) -> Vec<String> {
		self.news
			.lock()
			.map(|mut news| std::mem::take(&mut news.paired))
			.unwrap_or_default()
	}

	/// Reports each change once. A device's first download is not reported.
	pub fn take_changes(&self) -> Changes {
		self.news
			.lock()
			.map(|mut news| std::mem::take(&mut news.changes))
			.unwrap_or_default()
	}

	pub fn request_stop(&self) {
		let _ = self.stop.send(true);
	}

	/// Waits for the worker. Call off the UI thread; panic payloads are deliberately not exposed.
	pub fn shutdown(mut self) -> Result<()> {
		self.request_stop();
		if let Some(thread) = self.thread.take() {
			thread
				.join()
				.map_err(|_| anyhow::anyhow!("sync worker panicked"))?;
		}
		Ok(())
	}
}

impl Drop for SyncHandle {
	fn drop(&mut self) {
		self.request_stop();
	}
}

impl Core {
	pub fn start_sync(&self) -> Result<SyncHandle> {
		let mut slot = SyncSlot::acquire(self.sync_active.clone())?;
		let (stop, receiver) = watch::channel(false);
		let status = Arc::new(Mutex::new(SyncStatus::Connecting));
		slot.status = Some(status.clone());
		let worker_status = status.clone();
		let news = Arc::new(Mutex::new(News::default()));
		let worker_news = news.clone();
		let core = self.clone();
		let (started, startup) = std::sync::mpsc::sync_channel(1);
		let thread = std::thread::Builder::new()
			.name("airclip-sync".into())
			.spawn(move || {
				let _slot = slot;
				let runtime = match tokio::runtime::Builder::new_current_thread()
					.enable_all()
					.build()
				{
					Ok(runtime) => runtime,
					Err(error) => {
						let _ = started.send(Err(error));
						return;
					}
				};
				if started.send(Ok(())).is_err() {
					return;
				}
				runtime.block_on(reconnect(&core, receiver, &worker_status, &worker_news));
			})
			.context("start sync worker thread")?;
		match startup
			.recv()
			.context("sync worker exited during startup")?
		{
			Ok(()) => Ok(SyncHandle {
				stop,
				thread: Some(thread),
				status,
				news,
			}),
			Err(error) => {
				let _ = thread.join();
				Err(error).context("create sync runtime")
			}
		}
	}
}

fn set_status(status: &Mutex<SyncStatus>, value: SyncStatus) {
	if let Ok(mut status) = status.lock() {
		*status = value;
	}
}

async fn reconnect(
	core: &Core,
	mut stop: watch::Receiver<bool>,
	status: &Mutex<SyncStatus>,
	news: &Mutex<News>,
) {
	let mut delay = Duration::from_millis(250);
	loop {
		if *stop.borrow() {
			break;
		}
		set_status(status, SyncStatus::Connecting);
		let mut ready_since = None;
		let result = tokio::select! {
			biased;
			_ = stop.changed() => break,
			result = session(core, status, news, &mut ready_since) => result,
		};
		let Some(error) = result.err() else {
			break;
		};
		let unauthorized = error.downcast_ref::<SyncError>() == Some(&SyncError::Unauthorized)
			|| matches!(error.downcast_ref::<WebSocketError>(), Some(WebSocketError::Http(response)) if matches!(response.status().as_u16(), 401 | 403));
		if unauthorized {
			set_status(status, SyncStatus::Unauthorized);
			return;
		}
		if error.is::<storage::StreamChanged>() {
			set_status(status, SyncStatus::StreamChanged);
			return;
		}
		if error.is::<InvalidPairing>()
			|| matches!(
				error.downcast_ref::<SyncError>(),
				Some(SyncError::InvalidCursor | SyncError::InvalidRequest)
			) {
			set_status(
				status,
				SyncStatus::Failed {
					reason: error.to_string(),
				},
			);
			return;
		}
		set_status(
			status,
			SyncStatus::Retrying {
				reason: error.to_string(),
			},
		);
		if ready_since.is_some_and(|since| since.elapsed() >= SUSTAINED_READY) {
			delay = Duration::from_millis(250);
		}
		let jitter = Duration::from_millis(u64::from(uuid::Uuid::new_v4().as_bytes()[0]));
		tokio::select! {
			_ = stop.changed() => break,
			_ = tokio::time::sleep(delay + jitter) => {},
		}
		delay = (delay * 2).min(Duration::from_secs(30));
	}
	set_status(status, SyncStatus::Stopped);
}

async fn send(socket: &mut Socket, message: Message) -> Result<()> {
	tokio::time::timeout(WRITE_TIMEOUT, socket.send(message))
		.await
		.context("sync write timed out")?
		.context("send sync frame")
}

fn connection_options(
	pairing: Pairing,
) -> Result<(
	tokio_tungstenite::tungstenite::handshake::client::Request,
	Connector,
)> {
	if pairing.device_id.is_nil() {
		return Err(InvalidPairing("private pairing has an invalid device ID").into());
	}
	if pairing.device_token.len() != 64
		|| !pairing
			.device_token
			.bytes()
			.all(|byte| byte.is_ascii_hexdigit())
	{
		return Err(
			InvalidPairing("private pairing token must contain 64 hexadecimal characters").into(),
		);
	}
	let mut url = validate_url(&pairing.server_url)
		.map_err(|_| InvalidPairing("private pairing has an invalid HTTPS origin"))?;
	url.set_scheme("wss")
		.map_err(|_| InvalidPairing("cannot construct paired WSS origin"))?;
	url.set_path("/sync");
	let mut request = url
		.as_str()
		.into_client_request()
		.map_err(|_| InvalidPairing("cannot construct paired WSS handshake"))?;
	request.headers_mut().insert(
		"authorization",
		format!("Bearer {}", pairing.device_token)
			.parse()
			.map_err(|_| InvalidPairing("private pairing token is not a valid bearer token"))?,
	);
	let mut roots = rustls::RootCertStore::empty();
	roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
	if let Some(pem) = pairing.trusted_ca_pem {
		let certificates = rustls_pemfile::certs(&mut pem.as_bytes())
			.collect::<std::io::Result<Vec<_>>>()
			.map_err(|_| InvalidPairing("private pairing CA is not valid PEM"))?;
		if certificates.is_empty() {
			return Err(InvalidPairing("private pairing CA contains no certificates").into());
		}
		for certificate in certificates {
			roots.add(certificate).map_err(|_| {
				InvalidPairing("private pairing CA contains an invalid certificate")
			})?;
		}
	}
	let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
		rustls::crypto::ring::default_provider(),
	))
	.with_safe_default_protocol_versions()
	.map_err(|_| InvalidPairing("invalid TLS client configuration"))?
	.with_root_certificates(roots)
	.with_no_client_auth();
	Ok((request, Connector::Rustls(Arc::new(tls))))
}

async fn session(
	core: &Core,
	status: &Mutex<SyncStatus>,
	news: &Mutex<News>,
	ready_since: &mut Option<Instant>,
) -> Result<()> {
	let pairing = core.pairing().map_err(|error| {
		let recoverable = matches!(error.downcast_ref::<rusqlite::Error>(), Some(rusqlite::Error::SqliteFailure(code, _))
			if matches!(code.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
			| rusqlite::ErrorCode::SystemIoFailure | rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::DiskFull));
		if recoverable {
			error
		} else {
			anyhow::Error::new(InvalidPairing("cannot read a valid private pairing record"))
		}
	})?;
	let (request, connector) = connection_options(pairing)?;
	let websocket = WebSocketConfig::default()
		.max_message_size(Some(MAX_FRAME_BYTES))
		.max_frame_size(Some(MAX_FRAME_BYTES))
		.write_buffer_size(0)
		.max_write_buffer_size(MAX_FRAME_BYTES * 2);
	let (mut socket, response) = tokio::time::timeout(
		CONNECT_TIMEOUT,
		tokio_tungstenite::connect_async_tls_with_config(
			request,
			Some(websocket),
			false,
			Some(connector),
		),
	)
	.await
	.context("sync connection timed out")?
	.context("connect authenticated WSS")?;
	let stream = response
		.headers()
		.get(STREAM_HEADER)
		.and_then(|value| value.to_str().ok());
	storage::check_stream(&core.lock()?.db, stream)?;
	let after = core.cursor()?;
	send(
		&mut socket,
		Message::Text(serde_json::to_string(&ClientMessage::Resume { after })?.into()),
	)
	.await
	.context("send sync cursor")?;
	set_status(status, SyncStatus::Replaying);
	run_connected(core, status, news, &mut socket, after == 0, ready_since).await
}

async fn run_connected(
	core: &Core,
	status: &Mutex<SyncStatus>,
	news: &Mutex<News>,
	socket: &mut Socket,
	first_download: bool,
	ready_since: &mut Option<Instant>,
) -> Result<()> {
	let mut ready = false;
	let mut in_flight = None;
	let mut last_received = Instant::now();
	let mut replay_deadline = last_received + RESPONSE_TIMEOUT;
	let mut probe: Option<(Vec<u8>, Instant)> = None;
	loop {
		if ready
			&& in_flight.is_none()
			&& let Some(mutation) = core.pending().context("load durable outbox")?
		{
			let id = mutation.id;
			send(
				socket,
				Message::Text(serde_json::to_string(&ClientMessage::Mutate { mutation })?.into()),
			)
			.await?;
			in_flight = Some((id, Instant::now() + RESPONSE_TIMEOUT));
		}
		let mut deadline = probe
			.as_ref()
			.map_or(last_received + HEARTBEAT_IDLE, |(_, deadline)| *deadline);
		if !ready {
			deadline = deadline.min(replay_deadline);
		}
		if let Some((_, ack_deadline)) = in_flight {
			deadline = deadline.min(ack_deadline);
		}
		tokio::select! {
			message = socket.next() => {
				last_received = Instant::now();
				match message.context("sync connection ended")?.context("receive sync frame")? {
					Message::Text(text) => match serde_json::from_str::<ServerMessage>(&text).context("decode server message")? {
						ServerMessage::Change { change } => {
							if let Some(changes) = core.receive(change).context("commit received history")? {
								replay_deadline = Instant::now() + RESPONSE_TIMEOUT;
								if ready || !first_download { News::record(news, changes); }
							}
						},
						ServerMessage::DevicePaired { device_name } => {
							if let Ok(mut news) = news.lock() { news.paired.push(device_name); }
						},
						ServerMessage::Ready { through } => {
							let cursor = core.cursor()?;
							if ready || cursor != through { return Err(anyhow::Error::new(SyncError::InvalidCursor).context(format!("Ready at {through} does not match committed cursor {cursor}"))); }
							ready = true;
							*ready_since = Some(Instant::now());
							set_status(status, SyncStatus::Ready);
						},
						ServerMessage::Ack { mutation_id } => {
							if in_flight.map(|(id, _)| id) != Some(mutation_id) { return Err(anyhow::Error::new(SyncError::InvalidRequest).context("unexpected mutation acknowledgment")); }
							News::record(news, core.acknowledge(mutation_id)?);
							in_flight = None;
						},
						ServerMessage::Error { code, mutation_id } if code.rejects_mutation() => {
							let Some((id, _)) = in_flight else { return Err(SyncError::InvalidRequest.into()); };
							if mutation_id != Some(id) { return Err(SyncError::InvalidRequest.into()); }
							core.reject(id, code).with_context(|| format!("quarantine mutation {id}"))?;
							in_flight = None;
						},
						ServerMessage::Error { code, .. } => return Err(code.into()),
					},
					Message::Ping(bytes) => send(socket, Message::Pong(bytes)).await?,
					Message::Pong(bytes) => { if probe.as_ref().is_some_and(|(expected, _)| expected.as_slice() == bytes.as_ref()) { probe = None; } },
					Message::Close(_) => bail!("server closed sync connection"),
					_ => return Err(SyncError::InvalidRequest.into()),
				}
			},
			_ = core.wake.notified(), if ready && in_flight.is_none() => {},
			_ = tokio::time::sleep_until(deadline) => {
				let now = Instant::now();
				if !ready && now >= replay_deadline { bail!("server replay stalled before Ready"); }
				if in_flight.is_some_and(|(_, deadline)| now >= deadline) { bail!("mutation acknowledgment timed out"); }
				if probe.is_some() { bail!("heartbeat response timed out"); }
				let bytes = uuid::Uuid::new_v4().as_bytes().to_vec();
				send(socket, Message::Ping(bytes.clone().into())).await?;
				probe = Some((bytes, Instant::now() + HEARTBEAT_TIMEOUT));
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn slot_releases_on_startup_failure_and_panic_and_shutdown_reports_panic() -> Result<()> {
		let active = Arc::new(AtomicBool::new(false));
		{
			let _slot = SyncSlot::acquire(active.clone())?;
			assert!(SyncSlot::acquire(active.clone()).is_err());
		}
		let slot = SyncSlot::acquire(active.clone())?;
		let status = Arc::new(Mutex::new(SyncStatus::Ready));
		let worker_status = status.clone();
		let (stop, _) = watch::channel(false);
		let thread = std::thread::spawn(move || {
			let mut slot = slot;
			slot.status = Some(worker_status);
			panic!("injected worker panic");
		});
		let handle = SyncHandle {
			stop,
			thread: Some(thread),
			status: status.clone(),
			news: Arc::default(),
		};
		assert!(handle.shutdown().is_err());
		assert!(matches!(*status.lock().unwrap(), SyncStatus::Failed { .. }));
		let _slot = SyncSlot::acquire(active)?;
		Ok(())
	}
}
