//! The JNI functions behind the Android app's `Bridge` class. Requests and replies are the
//! iOS bridge's JSON; everything else stays in `airclip-ios` and `airclip-core`.

use airclip_ios::AirClip;
use jni::{
	JNIEnv,
	objects::{JClass, JString},
	sys::{jlong, jstring},
};

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_create(
	_env: JNIEnv,
	_class: JClass,
) -> jlong {
	Box::into_raw(Box::<AirClip>::default()) as jlong
}

/// Blocks, so the app calls it off the main thread.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_call(
	mut env: JNIEnv,
	_class: JClass,
	client: jlong,
	request: JString,
) -> jstring {
	// SAFETY: the handle comes from `create` and is freed only after every call has returned.
	let Some(client) = (unsafe { (client as *const AirClip).as_ref() }) else {
		return std::ptr::null_mut();
	};
	let Ok(request) = env.get_string(&request).map(String::from) else {
		return std::ptr::null_mut();
	};
	let reply = client.call(request.as_bytes());
	env.new_string(reply)
		.map_or(std::ptr::null_mut(), JString::into_raw)
}

/// Stops sync and releases the client. No call may be running or follow.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_free(
	_env: JNIEnv,
	_class: JClass,
	client: jlong,
) {
	if client != 0 {
		// SAFETY: guaranteed by the caller.
		unsafe { Box::from_raw(client as *mut AirClip) }.close();
	}
}
