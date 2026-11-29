mod admin;
mod store;
use airclip_protocol::{
	ADMIN_PAIRING_CODE_PATH, ADMIN_PASSWORD_PATH, ADMIN_SESSION_PATH, ClientMessage,
	MAX_FRAME_BYTES, PairRequest, SETUP_PATH, STREAM_HEADER, ServerMessage, SyncError,
};
use axum::{
	Json, Router,
	extract::{
		State,
		ws::{Message, WebSocket, WebSocketUpgrade},
	},
	http::{HeaderMap, StatusCode},
	response::IntoResponse,
	routing::{get, post},
};
use std::{sync::Arc, time::Duration};
pub use store::Store;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

#[derive(Clone)]
struct App {
	store: Arc<Store>,
	changed: watch::Sender<u64>,
	/// Names of newly paired devices.
	paired: broadcast::Sender<String>,
	admin: Arc<admin::Admin>,
}

pub fn router(store: Arc<Store>) -> Router {
	let (changed, _) = watch::channel(0);
	Router::new()
		.route("/pair", post(pair))
		.route("/sync", get(upgrade))
		.route(&format!("/{SETUP_PATH}"), get(admin::setup_state))
		.route(
			&format!("/{ADMIN_PASSWORD_PATH}"),
			post(admin::set_password),
		)
		.route(&format!("/{ADMIN_SESSION_PATH}"), post(admin::log_in))
		.route(
			&format!("/{ADMIN_PAIRING_CODE_PATH}"),
			post(admin::pairing_code),
		)
		.layer(axum::extract::DefaultBodyLimit::max(4096))
		.with_state(App {
			store,
			changed,
			paired: broadcast::channel(16).0,
			admin: Arc::default(),
		})
}

async fn pair(State(app): State<App>, Json(request): Json<PairRequest>) -> impl IntoResponse {
	let device_name = request.device_name.clone();
	match app.store.pair(request) {
		Ok(response) => {
			// Fails only when nobody is connected to hear it.
			let _ = app.paired.send(device_name);
			(StatusCode::OK, Json(response)).into_response()
		}
		Err(error) if error.is::<store::PairingRejected>() => {
			(StatusCode::BAD_REQUEST, "pairing failed").into_response()
		}
		Err(error) => {
			eprintln!("pairing failed: {error:#}");
			StatusCode::SERVICE_UNAVAILABLE.into_response()
		}
	}
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
	headers
		.get("authorization")
		.and_then(|v| v.to_str().ok())
		.and_then(|v| v.strip_prefix("Bearer "))
}

async fn upgrade(
	State(app): State<App>,
	headers: HeaderMap,
	ws: WebSocketUpgrade,
) -> impl IntoResponse {
	let Some(token) = bearer(&headers) else {
		return StatusCode::UNAUTHORIZED.into_response();
	};
	let device = match app.store.authenticate(token) {
		Ok(Some(device)) => device,
		Ok(None) => return StatusCode::UNAUTHORIZED.into_response(),
		Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
	};
	let Ok(stream) = app.store.stream_id() else {
		return StatusCode::SERVICE_UNAVAILABLE.into_response();
	};
	let upgrade = ws
		.write_buffer_size(0)
		.max_write_buffer_size(MAX_FRAME_BYTES * 2)
		.max_message_size(MAX_FRAME_BYTES)
		.max_frame_size(MAX_FRAME_BYTES)
		.on_upgrade(move |socket| session(app, device, socket));
	([(STREAM_HEADER, stream)], upgrade).into_response()
}

async fn send(socket: &mut WebSocket, message: ServerMessage) -> anyhow::Result<()> {
	let text = serde_json::to_string(&message)?;
	tokio::time::timeout(
		Duration::from_secs(5),
		socket.send(Message::Text(text.into())),
	)
	.await??;
	Ok(())
}

async fn send_error(
	socket: &mut WebSocket,
	code: SyncError,
	mutation_id: Option<Uuid>,
) -> anyhow::Result<()> {
	send(socket, ServerMessage::Error { code, mutation_id }).await
}

async fn session(app: App, device: String, mut socket: WebSocket) {
	if let Err(error) = run_session(&app, &device, &mut socket).await {
		// Parse errors can quote what was sent, which may be clipboard text.
		if error.is::<serde_json::Error>() {
			eprintln!("sync session for device {device} ended: invalid message");
		} else {
			eprintln!("sync session for device {device} ended: {error:#}");
		}
	}
	let _ = tokio::time::timeout(Duration::from_secs(1), socket.send(Message::Close(None))).await;
}

async fn run_session(app: &App, device: &str, socket: &mut WebSocket) -> anyhow::Result<()> {
	let mut changed = app.changed.subscribe();
	let mut paired = app.paired.subscribe();
	let first = tokio::time::timeout(Duration::from_secs(10), socket.recv())
		.await?
		.ok_or_else(|| anyhow::anyhow!("connection ended"))??;
	let ClientMessage::Resume { after } = serde_json::from_str(first.to_text()?)? else {
		anyhow::bail!("expected resume");
	};
	let mut cursor = after;
	if after > app.store.latest_sequence()? {
		send_error(socket, SyncError::InvalidCursor, None).await?;
		return Ok(());
	}
	let mut ready = false;
	let mut tick = tokio::time::interval(Duration::from_millis(250));
	loop {
		if !app.store.active(device)? {
			send_error(socket, SyncError::Unauthorized, None).await?;
			return Ok(());
		}
		while let Ok(device_name) = paired.try_recv() {
			send(socket, ServerMessage::DevicePaired { device_name }).await?;
		}
		// The database is the stream. Notifications only wake readers; replay and live use the same cursor.
		let changes = app.store.changes(cursor)?;
		let backlog = !changes.is_empty();
		if backlog {
			for change in changes {
				if !app.store.active(device)? {
					send_error(socket, SyncError::Unauthorized, None).await?;
					return Ok(());
				}
				cursor = change.sequence;
				send(socket, ServerMessage::Change { change }).await?;
			}
		} else if !ready {
			send(socket, ServerMessage::Ready { through: cursor }).await?;
			ready = true;
		}
		tokio::select! {
			// Look for the next batch at once, while still taking whatever the socket has ready.
			_ = std::future::ready(()), if backlog => {}
			message = socket.recv() => {
				match message {
					Some(Ok(Message::Text(text))) => {
						let ClientMessage::Mutate { mutation } = serde_json::from_str(&text)? else { anyhow::bail!("unexpected resume"); };
						if !ready {
							send_error(socket, SyncError::InvalidRequest, Some(mutation.id)).await?;
							return Ok(());
						}
						if let Err(error) = app.store.commit(device, &mutation) {
							let code = error.downcast_ref::<SyncError>().copied().unwrap_or_else(|| {
								eprintln!("could not commit a mutation from device {device}: {error:#}");
								SyncError::Temporary
							});
							send_error(socket, code, Some(mutation.id)).await?;
							if code.rejects_mutation() { continue; }
							return Ok(());
						}
						app.changed.send_modify(|version| *version = version.wrapping_add(1));
						send(socket, ServerMessage::Ack { mutation_id: mutation.id }).await?;
					}
					Some(Ok(Message::Ping(data))) => { tokio::time::timeout(Duration::from_secs(5), socket.send(Message::Pong(data))).await??; }
					Some(Ok(Message::Pong(_))) => {},
					_ => return Ok(()),
				}
			}
			_ = changed.changed() => {},
			_ = tick.tick() => {},
		}
	}
}
