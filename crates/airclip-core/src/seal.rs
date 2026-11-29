//! Password encryption for locked entries: Argon2id, then XChaCha20-Poly1305.

use airclip_protocol::{SEAL_NONCE_BYTES, SEAL_SALT_BYTES, Sealed};
use anyhow::{Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
	Key, KeyInit, XChaCha20Poly1305, XNonce,
	aead::{Aead, OsRng, rand_core::RngCore},
};

// Stored entries depend on these, so they do not follow the crate's defaults.
const MEMORY_KIB: u32 = 19 * 1024;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;
const KEY_BYTES: usize = 32;

#[derive(Debug)]
pub struct WrongPassword;

impl std::fmt::Display for WrongPassword {
	fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		formatter.write_str("That password is not correct.")
	}
}

impl std::error::Error for WrongPassword {}

fn cipher(password: &str, salt: &[u8]) -> Result<XChaCha20Poly1305> {
	let params = Params::new(MEMORY_KIB, ITERATIONS, LANES, Some(KEY_BYTES))
		.map_err(|error| anyhow::anyhow!("key derivation settings: {error}"))?;
	let mut key = [0; KEY_BYTES];
	Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
		.hash_password_into(password.as_bytes(), salt, &mut key)
		.map_err(|error| anyhow::anyhow!("derive key: {error}"))?;
	Ok(XChaCha20Poly1305::new(Key::from_slice(&key)))
}

pub(crate) fn seal(text: &str, password: &str) -> Result<Sealed> {
	let mut salt = [0; SEAL_SALT_BYTES];
	let mut nonce = [0; SEAL_NONCE_BYTES];
	OsRng.fill_bytes(&mut salt);
	OsRng.fill_bytes(&mut nonce);
	let data = cipher(password, &salt)?
		.encrypt(XNonce::from_slice(&nonce), text.as_bytes())
		.map_err(|_| anyhow::anyhow!("encrypt entry"))?;
	Ok(Sealed {
		salt: hex::encode(salt),
		nonce: hex::encode(nonce),
		data: hex::encode(data),
	})
}

pub(crate) fn open(sealed: &Sealed, password: &str) -> Result<String> {
	anyhow::ensure!(sealed.valid(), "the locked entry is damaged");
	let salt = hex::decode(&sealed.salt)?;
	let nonce = hex::decode(&sealed.nonce)?;
	let data = hex::decode(&sealed.data)?;
	let text = cipher(password, &salt)?
		.decrypt(XNonce::from_slice(&nonce), data.as_slice())
		.map_err(|_| WrongPassword)?;
	String::from_utf8(text).context("the locked entry is not text")
}
