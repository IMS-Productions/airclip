//! The C interface the iOS app links against: JSON requests in, JSON replies out. Everything
//! protocol and storage related stays in `airclip-core`.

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
	let reply = catch_unwind(AssertUnwindSafe(|| {
		let client = client.ok_or_else(|| anyhow::anyhow!("there is no client"))?;
		// Not quoted in the error: requests carry passwords and tokens.
		let request: Request = serde_json::from_slice(request.to_bytes())
			.map_err(|_| anyhow::anyhow!("the request was not understood"))?;
		request::handle(&client.state, request)
	}))
	.unwrap_or_else(|_| Err(anyhow::anyhow!("airclip stopped unexpectedly")));
	// JSON escapes NUL, so the reply cannot contain one.
	CString::new(request::reply(reply)).map_or(std::ptr::null_mut(), CString::into_raw)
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
		let client = unsafe { Box::from_raw(client) };
		if let Ok(mut state) = client.state.lock() {
			// A failure has nowhere to go, and the client is going away.
			let _ = state.close();
		}
	}
}

// The Swift wrapper shares one client between threads.
const _: () = {
	const fn shared<T: Send + Sync>() {}
	shared::<AirClip>();
};
