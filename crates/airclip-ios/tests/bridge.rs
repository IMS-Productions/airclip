//! Drives the C interface against a real server over TLS, as the app does.

#[path = "../../airclip-server/tests/common/mod.rs"]
mod common;

use airclip_core::{Core, ServerAddress};
use airclip_ios::{AirClip, airclip_call, airclip_free, airclip_free_string, airclip_new};
use airclip_server::Store;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
	ffi::{CStr, CString},
	path::Path,
	sync::Arc,
	time::{Duration, Instant},
};

const PASSWORD: &str = "correct horse battery";

fn other_has(other: &Core, wanted: impl Fn(&[airclip_core::Clip]) -> bool) {
	let deadline = Instant::now() + Duration::from_secs(10);
	while !wanted(&other.history().unwrap()) {
		assert!(Instant::now() < deadline, "the other device never matched");
		std::thread::sleep(Duration::from_millis(50));
	}
}

struct Client(*mut AirClip);

impl Client {
	fn send(&self, request: Value) -> Value {
		let request = CString::new(request.to_string()).unwrap();
		// SAFETY: the client lives as long as self, and the reply is freed once copied.
		unsafe {
			let reply = airclip_call(self.0, request.as_ptr());
			let decoded = serde_json::from_slice(CStr::from_ptr(reply).to_bytes()).unwrap();
			airclip_free_string(reply);
			decoded
		}
	}

	fn ok(&self, request: Value) -> Value {
		let reply = self.send(request);
		assert!(reply.get("error").is_none(), "{reply}");
		reply["ok"].clone()
	}

	fn error(&self, request: Value) -> String {
		let reply = self.send(request);
		reply["error"]["message"]
			.as_str()
			.unwrap_or_else(|| panic!("expected an error: {reply}"))
			.into()
	}

	fn history_when(&self, wanted: impl Fn(&[Value]) -> bool) -> Result<Vec<Value>> {
		let deadline = Instant::now() + Duration::from_secs(10);
		loop {
			let rows = self.ok(json!({"op": "history"}));
			let rows = rows.as_array().context("history is a list")?;
			if wanted(rows) && self.ok(json!({"op": "poll"}))["status"] == "ready" {
				return Ok(rows.clone());
			}
			assert!(Instant::now() < deadline, "history never matched: {rows:?}");
			std::thread::sleep(Duration::from_millis(50));
		}
	}
}

impl Drop for Client {
	fn drop(&mut self) {
		// SAFETY: freed once, with no call running.
		unsafe { airclip_free(self.0) }
	}
}

fn on_disk(directory: &Path, needle: &str) -> Result<bool> {
	for entry in std::fs::read_dir(directory)? {
		if std::fs::read(entry?.path())?
			.windows(needle.len())
			.any(|window| window == needle.as_bytes())
		{
			return Ok(true);
		}
	}
	Ok(false)
}

#[tokio::test(flavor = "multi_thread")]
async fn sets_up_syncs_reopens_and_pairs_again() -> Result<()> {
	let data = tempfile::tempdir()?;
	let store = Arc::new(Store::open(data.path().join("server.sqlite"))?);
	let tls = common::TlsServer::start(airclip_server::router(store.clone())).await?;
	let url = tls.url.clone();
	let pem = tls.pem.clone();
	let result = tokio::task::spawn_blocking(move || exercise(&store, &url, &pem)).await?;
	drop(tls);
	result
}

fn exercise(store: &Store, url: &str, pem: &str) -> Result<()> {
	let port = url
		.trim_end_matches('/')
		.rsplit(':')
		.next()
		.context("port")?;
	let server = json!({"host": "127.0.0.1", "port": port, "ca_pem": pem});
	let client = Client(airclip_new());

	let checked = client.ok(json!({"op": "check_server", "server": server}));
	assert_eq!(checked["password_set"], false);
	let bad_port = json!({"host": "127.0.0.1", "port": "0x", "ca_pem": pem});
	assert_eq!(
		client.error(json!({"op": "check_server", "server": bad_port})),
		"Enter a port from 1 to 65535."
	);

	let pair = |method: &str, secret: &str| json!({"op": "pair", "server": server, "method": method, "secret": secret, "device_name": "phone"});
	assert!(
		client
			.error(pair("new_password", "short"))
			.contains("at least")
	);
	assert_eq!(
		client.send(pair("password", PASSWORD))["error"]["kind"],
		"not_set_up"
	);
	let credential = client.ok(pair("new_password", PASSWORD));
	assert_eq!(
		client.send(pair("new_password", "someone else's"))["error"]["kind"],
		"already_set_up"
	);
	assert!(
		client
			.error(pair("password", "wrong password"))
			.contains("rejected")
	);

	let directory = tempfile::tempdir()?;
	let history = directory.path().join("history");
	let open = |credential: &Value, fresh: bool, repaired: bool| json!({"op": "open", "directory": history, "credential": credential, "fresh": fresh, "repaired": repaired});
	client.ok(open(&credential, true, false));
	client.ok(json!({"op": "start"}));
	assert!(client.history_when(|rows| rows.is_empty())?.is_empty());

	// A second device adds entries, one of them locked.
	let other_address = ServerAddress::from_url(url, Some(pem.into()))?;
	let code = other_address.log_in(PASSWORD)?.pairing_code()?.code;
	let other = Core::open(
		directory.path().join("other"),
		Some(other_address.pair(code, "desk".into())?),
	)?;
	other.capture("first".into())?;
	let secret = other.capture("hidden words".into())?.context("secret")?;
	other.lock_entry(secret, "entry password")?;
	let long = format!("second\n{}", "long ".repeat(100));
	let newest = other.capture(long.clone())?.context("newest")?;
	let other_sync = other.start_sync()?;

	let rows = client.history_when(|rows| rows.len() == 3)?;
	assert_eq!(rows[0]["id"], newest.to_string());
	assert_eq!(rows[0]["device"], "desk");
	assert_eq!(
		rows[0]["preview"].as_str().map(|p| p.chars().count()),
		Some(121)
	);
	assert_eq!(rows[1]["preview"], Value::Null);
	assert_eq!(rows[2]["preview"], "first");
	assert_eq!(client.ok(json!({"op": "text", "id": newest})), long);
	assert_eq!(
		client.error(json!({"op": "text", "id": secret, "password": "nope"})),
		"That password is not correct."
	);
	assert_eq!(
		client.ok(json!({"op": "text", "id": secret, "password": "entry password"})),
		"hidden words"
	);

	// Reopening reads the saved history before any connection.
	client.ok(json!({"op": "stop"}));
	assert_eq!(client.ok(json!({"op": "poll"}))["status"], "stopped");
	client.ok(json!({"op": "close"}));
	client.ok(open(&credential, false, false));
	assert_eq!(
		client.ok(json!({"op": "history"})).as_array().map(Vec::len),
		Some(3)
	);

	// Revoked, then paired again through the saved server.
	client.ok(json!({"op": "start"}));
	client.history_when(|rows| rows.len() == 3)?;
	let device = store
		.devices()?
		.into_iter()
		.find(|(_, name, _)| name == "phone")
		.context("the phone is listed")?;
	store.revoke(&device.0)?;
	let deadline = Instant::now() + Duration::from_secs(10);
	while client.ok(json!({"op": "poll"}))["status"] != "unauthorized" {
		assert!(Instant::now() < deadline, "revocation never noticed");
		std::thread::sleep(Duration::from_millis(50));
	}
	let saved = json!({"credential": credential});
	assert_eq!(
		client.ok(json!({"op": "check_server", "server": saved}))["password_set"],
		true
	);
	let code = other_address.log_in(PASSWORD)?.pairing_code()?.code;
	let replacement = client.ok(
		json!({"op": "pair", "server": saved, "method": "code", "secret": code, "device_name": "phone"}),
	);
	client.ok(open(&replacement, false, true));
	client.ok(json!({"op": "start"}));
	other.capture("after pairing again".into())?;
	let rows = client.history_when(|rows| rows.len() == 4)?;
	assert_eq!(rows[0]["preview"], "after pairing again");
	assert_eq!(rows[3]["preview"], "first");

	// Editing from the phone reaches the other device.
	client.ok(json!({"op": "capture", "text": "from the phone"}));
	assert_eq!(
		client.error(json!({"op": "capture", "text": ""})),
		"The clipboard has no text."
	);
	assert!(
		client
			.error(json!({"op": "capture", "text": "x".repeat(1024 * 1024 + 1)}))
			.contains("too large")
	);
	let rows = client.history_when(|rows| rows.len() == 5 && rows[0]["local"] == false)?;
	let mine = rows[0]["id"].clone();
	client.ok(json!({"op": "rename", "id": mine, "name": "  Mine  "}));
	assert!(
		client
			.error(json!({"op": "lock", "id": mine, "password": "short"}))
			.contains("at least")
	);
	client.ok(json!({"op": "lock", "id": mine, "password": "phone password"}));
	let rows = client.history_when(|rows| rows[0]["preview"].is_null())?;
	assert_eq!(rows[0]["name"], "Mine");
	other_has(&other, |clips| {
		clips
			.iter()
			.any(|clip| clip.name.as_deref() == Some("Mine") && clip.content.text().is_none())
	});
	client.ok(json!({"op": "delete", "id": mine}));
	client.history_when(|rows| rows.len() == 4)?;
	other_has(&other, |clips| clips.len() == 4);

	// A client that did not sign in with the password has to before it can issue a code.
	client.ok(json!({"op": "close"}));
	let fresh = Client(airclip_new());
	fresh.ok(open(&replacement, false, false));
	fresh.ok(json!({"op": "start"}));
	fresh.history_when(|rows| rows.len() == 4)?;
	assert_eq!(
		fresh.send(json!({"op": "pairing_code"}))["error"]["kind"],
		"sign_in"
	);
	let issued = fresh.ok(json!({"op": "pairing_code", "password": PASSWORD}));
	let code = issued["code"].as_str().context("code")?;
	assert_eq!(code.len(), 6);
	other_address.pair(code.into(), "tablet".into())?;
	let deadline = Instant::now() + Duration::from_secs(10);
	while fresh.ok(json!({"op": "poll"}))["paired"] != json!(["tablet"]) {
		assert!(Instant::now() < deadline, "the pairing was never reported");
		std::thread::sleep(Duration::from_millis(50));
	}
	// The session is kept for the next code.
	fresh.ok(json!({"op": "pairing_code"}));
	fresh.ok(json!({"op": "close"}));
	let token = serde_json::from_str::<Value>(replacement.as_str().context("credential")?)?;
	assert!(!on_disk(
		&history,
		token["device_token"].as_str().context("token")?
	)?);
	other_sync.shutdown()?;
	Ok(())
}
