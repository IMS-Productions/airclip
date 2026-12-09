//! The C interface the iOS app links against, and `AirClip::call`, which the Android bridge uses:
//! JSON requests in, JSON replies out. Everything protocol and storage related stays in
//! `airclip-core`.

mod request;

use request::{Request, State};
use std::{
	ffi::{CStr, CString, c_char},
	panic::{AssertUnwindSafe, catch_unwind},
	sync::Mutex,
};

#[derive(Default)]
pub struct AirClip {
	state: Mutex<State>,
}

impl AirClip {
	/// Takes a JSON request and returns {"ok": ...} or {"error": {...}}. Other bridges, such as
	/// the Android one, call this directly.
	pub fn call(&self, request: &[u8]) -> String {
		let reply = catch_unwind(AssertUnwindSafe(|| {
			// Not quoted in the error: requests carry passwords and tokens.
			let request: Request = serde_json::from_slice(request)
				.map_err(|_| anyhow::anyhow!("the request was not understood"))?;
			request::handle(&self.state, request)
		}))
		.unwrap_or_else(|_| Err(anyhow::anyhow!("airclip stopped unexpectedly")));
		request::reply(reply)
	}

	/// Stops sync. A failure has nowhere to go, and the client is going away.
	pub fn close(&self) {
		if let Ok(mut state) = self.state.lock() {
			let _ = state.close();
		}
	}
}

#[unsafe(no_mangle)]
pub extern "C" fn airclip_new() -> *mut AirClip {
	Box::into_raw(Box::default())
}

/// # Safety
/// `client` must come from `airclip_new` and not have been freed. `request` must be a
/// NUL-terminated string that stays valid for the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn airclip_call(
	client: *const AirClip,
	request: *const c_char,
) -> *mut c_char {
	// SAFETY: guaranteed by the caller.
	let (client, request) = unsafe { (client.as_ref(), CStr::from_ptr(request)) };
	let reply = match client {
		Some(client) => client.call(request.to_bytes()),
		None => request::reply(Err(anyhow::anyhow!("there is no client"))),
	};
	// JSON escapes NUL, so the reply cannot contain one.
	CString::new(reply).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// `reply` must come from `airclip_call` and not have been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn airclip_free_string(reply: *mut c_char) {
	if !reply.is_null() {
		// SAFETY: guaranteed by the caller.
		drop(unsafe { CString::from_raw(reply) });
	}
}

/// # Safety
/// `client` must come from `airclip_new`, not have been freed, and not be in use.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn airclip_free(client: *mut AirClip) {
	if !client.is_null() {
		// SAFETY: guaranteed by the caller.
		unsafe { Box::from_raw(client) }.close();
	}
}

// The Swift wrapper shares one client between threads.
const _: () = {
	const fn shared<T: Send + Sync>() {}
	shared::<AirClip>();
};
