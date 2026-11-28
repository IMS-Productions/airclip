use crate::{
	App,
	store::{hash, secret},
};
use airclip_protocol::{
	ADMIN_PAIRING_CODE_SECONDS, AdminSessionResponse, PairingCodeResponse, PasswordRequest,
	SetupState, acceptable_new_password,
};
use argon2::{
	Argon2,
	password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use axum::{
	Json,
	extract::State,
	http::{HeaderMap, StatusCode},
	response::{IntoResponse, Response},
};
use rand::rngs::OsRng;
use std::{
	collections::HashMap,
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const SESSION_LIFETIME: Duration = Duration::from_secs(15 * 60);
const FAILED_ATTEMPT_DELAY: Duration = Duration::from_secs(1);

/// Admin sessions live only in memory and never authenticate the clipboard stream.
pub(crate) struct Admin {
	sessions: Mutex<HashMap<Vec<u8>, Instant>>,
	// One password operation at a time bounds both guessing speed and hashing memory.
	password_gate: Arc<Semaphore>,
}

impl Default for Admin {
	fn default() -> Self {
		Self {
			sessions: Mutex::default(),
			password_gate: Arc::new(Semaphore::new(1)),
		}
	}
}

impl Admin {
	fn password_slot(&self) -> Result<OwnedSemaphorePermit, StatusCode> {
		self.password_gate
			.clone()
			.try_acquire_owned()
			.map_err(|_| StatusCode::TOO_MANY_REQUESTS)
	}

	fn open_session(&self) -> Result<Response, StatusCode> {
		let token = secret();
		let mut sessions = self.sessions.lock().map_err(unavailable)?;
		let now = Instant::now();
		sessions.retain(|_, expires| *expires > now);
		sessions.insert(hash(&token), now + SESSION_LIFETIME);
		Ok(Json(AdminSessionResponse { token }).into_response())
	}

	fn authorized(&self, headers: &HeaderMap) -> Result<bool, StatusCode> {
		let Some(token) = crate::bearer(headers) else {
			return Ok(false);
		};
		Ok(self
			.sessions
			.lock()
			.map_err(unavailable)?
			.get(&hash(token))
			.is_some_and(|expires| *expires > Instant::now()))
	}
}

fn unavailable<E>(_: E) -> StatusCode {
	StatusCode::SERVICE_UNAVAILABLE
}

pub(crate) async fn setup_state(State(app): State<App>) -> Result<Json<SetupState>, StatusCode> {
	Ok(Json(SetupState {
		master_password_set: app.store.password_hash().map_err(unavailable)?.is_some(),
	}))
}

pub(crate) async fn set_password(
	State(app): State<App>,
	Json(request): Json<PasswordRequest>,
) -> Result<Response, StatusCode> {
	if !acceptable_new_password(&request.password) {
		return Err(StatusCode::UNPROCESSABLE_ENTITY);
	}
	if app.store.password_hash().map_err(unavailable)?.is_some() {
		return Err(StatusCode::CONFLICT);
	}
	let slot = app.admin.password_slot()?;
	let hashed = tokio::task::spawn_blocking(move || {
		let _slot = slot;
		Argon2::default()
			.hash_password(
				request.password.as_bytes(),
				&SaltString::generate(&mut OsRng),
			)
			.map(|hash| hash.to_string())
	})
	.await
	.map_err(unavailable)?
	.map_err(unavailable)?;
	if !app.store.set_password_hash(&hashed).map_err(unavailable)? {
		return Err(StatusCode::CONFLICT);
	}
	app.admin.open_session()
}

pub(crate) async fn log_in(
	State(app): State<App>,
	Json(request): Json<PasswordRequest>,
) -> Result<Response, StatusCode> {
	let Some(stored) = app.store.password_hash().map_err(unavailable)? else {
		return Err(StatusCode::CONFLICT);
	};
	let slot = app.admin.password_slot()?;
	// A separate task keeps the failure delay in force if the caller disconnects early.
	let verified = tokio::spawn(async move {
		let verified = tokio::task::spawn_blocking(move || {
			let stored = PasswordHash::new(&stored).map_err(unavailable)?;
			Ok::<_, StatusCode>(
				Argon2::default()
					.verify_password(request.password.as_bytes(), &stored)
					.is_ok(),
			)
		})
		.await
		.map_err(unavailable)??;
		if !verified {
			tokio::time::sleep(FAILED_ATTEMPT_DELAY).await;
		}
		drop(slot);
		Ok::<_, StatusCode>(verified)
	})
	.await
	.map_err(unavailable)??;
	if !verified {
		return Err(StatusCode::UNAUTHORIZED);
	}
	app.admin.open_session()
}

pub(crate) async fn pairing_code(
	State(app): State<App>,
	headers: HeaderMap,
) -> Result<Json<PairingCodeResponse>, StatusCode> {
	if !app.admin.authorized(&headers)? {
		return Err(StatusCode::UNAUTHORIZED);
	}
	let code = app
		.store
		.short_pairing_code(ADMIN_PAIRING_CODE_SECONDS)
		.map_err(unavailable)?;
	Ok(Json(PairingCodeResponse {
		code,
		expires_in_seconds: ADMIN_PAIRING_CODE_SECONDS,
	}))
}
