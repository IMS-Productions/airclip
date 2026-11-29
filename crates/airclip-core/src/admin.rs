use crate::{Pairing, validate_url};
use airclip_protocol::{
	ADMIN_PAIRING_CODE_PATH, ADMIN_PASSWORD_PATH, ADMIN_SESSION_PATH, AdminSessionResponse,
	MIN_PASSWORD_CHARS, PairingCodeResponse, PasswordRequest, SETUP_PATH, SetupState,
};
use anyhow::{Context, Result, bail};
use reqwest::blocking::{Client, RequestBuilder, Response};
use std::{net::Ipv6Addr, time::Duration};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerError {
	Unreachable,
	WrongPassword,
	NotSetUp,
	AlreadySetUp,
	PasswordNotAccepted,
	InvalidPairingCode,
	SessionExpired,
	Busy,
	Unexpected(u16),
}

impl std::fmt::Display for ServerError {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		match self {
			Self::Unreachable => formatter.write_str(
				"Could not reach the server. Check the host and port, that the server is running, and that it is served over HTTPS with a trusted certificate.",
			),
			Self::WrongPassword => formatter.write_str("The master password was rejected. Try again."),
			Self::NotSetUp => formatter.write_str("The server has no master password yet."),
			Self::AlreadySetUp => formatter.write_str("The server already has a master password."),
			Self::PasswordNotAccepted => write!(
				formatter,
				"The password must be at least {MIN_PASSWORD_CHARS} characters and not excessively long."
			),
			Self::InvalidPairingCode => formatter.write_str(
				"That one-time code did not work. It may be mistyped, expired, already used, or cancelled after too many wrong guesses. Check it, or generate a new code.",
			),
			Self::SessionExpired => formatter.write_str("The admin session has expired."),
			Self::Busy => formatter.write_str("The server is busy. Wait a moment and try again."),
			Self::Unexpected(status) => write!(
				formatter,
				"The server gave an unexpected response (HTTP {status}). Check the port and that the server is up to date."
			),
		}
	}
}

impl std::error::Error for ServerError {}

pub(crate) fn client(trusted_ca_pem: Option<&str>) -> Result<Client> {
	let mut builder = Client::builder()
		.timeout(REQUEST_TIMEOUT)
		.redirect(reqwest::redirect::Policy::none());
	if let Some(pem) = trusted_ca_pem {
		builder = builder.add_root_certificate(
			reqwest::Certificate::from_pem(pem.as_bytes()).context("parse server CA")?,
		);
	}
	builder.build().context("create HTTPS client")
}

pub(crate) fn send(request: RequestBuilder) -> Result<Response> {
	request
		.send()
		.map_err(|error| anyhow::Error::new(error.without_url()).context(ServerError::Unreachable))
}

pub(crate) fn failure(status: u16, specific: &[(u16, ServerError)]) -> anyhow::Error {
	let error = specific
		.iter()
		.find(|(code, _)| *code == status)
		.map(|(_, error)| error.clone())
		.unwrap_or(match status {
			429 => ServerError::Busy,
			status => ServerError::Unexpected(status),
		});
	error.into()
}

fn decode<T: serde::de::DeserializeOwned>(
	response: Response,
	specific: &[(u16, ServerError)],
) -> Result<T> {
	let status = response.status().as_u16();
	if !response.status().is_success() {
		return Err(failure(status, specific));
	}
	response.json().map_err(|error| {
		anyhow::Error::new(error.without_url()).context(ServerError::Unexpected(status))
	})
}

/// A validated HTTPS origin. All requests are blocking; call from a host worker thread.
#[derive(Clone)]
pub struct ServerAddress {
	url: url::Url,
	trusted_ca_pem: Option<String>,
}

impl ServerAddress {
	pub fn new(host: &str, port: u16, trusted_ca_pem: Option<String>) -> Result<Self> {
		let host = host.trim();
		let bare = host
			.strip_prefix('[')
			.and_then(|host| host.strip_suffix(']'))
			.unwrap_or(host);
		let authority = if bare.parse::<Ipv6Addr>().is_ok() {
			format!("[{bare}]")
		} else if host.is_empty()
			|| host.contains(|c: char| c.is_whitespace() || "/\\@?#:[]%".contains(c))
		{
			bail!("Enter only a host name or IP address, such as clipboard.example.com.");
		} else {
			host.into()
		};
		if port == 0 {
			bail!("Enter a port from 1 to 65535.");
		}
		Self::from_url(&format!("https://{authority}:{port}/"), trusted_ca_pem)
			.context("Enter only a host name or IP address, such as clipboard.example.com.")
	}

	pub fn from_url(url: &str, trusted_ca_pem: Option<String>) -> Result<Self> {
		Ok(Self {
			url: validate_url(url)?,
			trusted_ca_pem,
		})
	}

	pub fn url(&self) -> &str {
		self.url.as_str()
	}

	fn client(&self) -> Result<Client> {
		client(self.trusted_ca_pem.as_deref())
	}

	pub fn master_password_set(&self) -> Result<bool> {
		let response = send(self.client()?.get(self.url.join(SETUP_PATH)?))?;
		Ok(decode::<SetupState>(response, &[])?.master_password_set)
	}

	pub fn set_master_password(&self, password: &str) -> Result<AdminSession> {
		self.open_session(
			ADMIN_PASSWORD_PATH,
			password,
			&[
				(409, ServerError::AlreadySetUp),
				(422, ServerError::PasswordNotAccepted),
			],
		)
	}

	/// Sets the first master password. Returns `None` if someone else set a different one first.
	pub fn create_master_password(&self, password: &str) -> Result<Option<AdminSession>> {
		match self.set_master_password(password) {
			Ok(admin) => Ok(Some(admin)),
			// A retry after a lost response finds our own password already in place.
			Err(error) if error.downcast_ref() == Some(&ServerError::AlreadySetUp) => {
				match self.log_in(password) {
					Ok(admin) => Ok(Some(admin)),
					Err(error) if error.downcast_ref() == Some(&ServerError::WrongPassword) => {
						Ok(None)
					}
					Err(error) => Err(error),
				}
			}
			Err(error) => Err(error),
		}
	}

	pub fn log_in(&self, password: &str) -> Result<AdminSession> {
		self.open_session(
			ADMIN_SESSION_PATH,
			password,
			&[
				(401, ServerError::WrongPassword),
				(409, ServerError::NotSetUp),
				// A body over the server limit cannot be the master password.
				(413, ServerError::WrongPassword),
			],
		)
	}

	fn open_session(
		&self,
		path: &str,
		password: &str,
		errors: &[(u16, ServerError)],
	) -> Result<AdminSession> {
		let request = self
			.client()?
			.post(self.url.join(path)?)
			.json(&PasswordRequest {
				password: password.into(),
			});
		let response: AdminSessionResponse = decode(send(request)?, errors)?;
		Ok(AdminSession {
			server: self.clone(),
			token: response.token,
		})
	}

	/// Exchange a one-time code for a device credential.
	pub fn pair(&self, code: String, device_name: String) -> Result<Pairing> {
		crate::pair(self.url(), code, device_name, self.trusted_ca_pem.clone())
	}
}

pub struct PairingCode {
	pub code: String,
	pub expires_in: Duration,
}

/// Authorizes admin requests only. Held in memory and never persisted.
#[derive(Clone)]
pub struct AdminSession {
	server: ServerAddress,
	token: String,
}

impl AdminSession {
	pub fn server(&self) -> &ServerAddress {
		&self.server
	}

	pub fn pairing_code(&self) -> Result<PairingCode> {
		let request = self
			.server
			.client()?
			.post(self.server.url.join(ADMIN_PAIRING_CODE_PATH)?)
			.bearer_auth(&self.token);
		let response: PairingCodeResponse =
			decode(send(request)?, &[(401, ServerError::SessionExpired)])?;
		Ok(PairingCode {
			code: response.code,
			expires_in: Duration::from_secs(response.expires_in_seconds),
		})
	}
}
