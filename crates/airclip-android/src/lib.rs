//! The JNI functions behind the Android app's `Bridge` class. Requests and replies are the
//! iOS bridge's JSON; everything else stays in `airclip-ios` and `airclip-core`.

use airclip_ios::AirClip;
use jni::{
	EnvUnowned,
	errors::LogErrorAndDefault,
	objects::{JClass, JString},
	sys::jlong,
};

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_create(
	_env: EnvUnowned<'_>,
	_class: JClass<'_>,
) -> jlong {
	Box::into_raw(Box::<AirClip>::default()) as jlong
}

/// Blocks, so the app calls it off the main thread. Returns null if JNI fails; the error is
/// logged without the request, which can hold passwords.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_call<'local>(
	mut env: EnvUnowned<'local>,
	_class: JClass<'local>,
	client: jlong,
	request: JString<'local>,
) -> JString<'local> {
	// SAFETY: the handle comes from `create` and is freed only after every call has returned.
	let Some(client) = (unsafe { (client as *const AirClip).as_ref() }) else {
		return JString::default();
	};
	env.with_env(|env| -> jni::errors::Result<_> {
		let request = request.try_to_string(env)?;
		JString::from_str(env, client.call(request.as_bytes()))
	})
	.resolve::<LogErrorAndDefault>()
}

/// Stops sync and releases the client. No call may be running or follow.
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_imsproductions_airclip_Bridge_free(
	_env: EnvUnowned<'_>,
	_class: JClass<'_>,
	client: jlong,
) {
	if client != 0 {
		// SAFETY: guaranteed by the caller.
		unsafe { Box::from_raw(client as *mut AirClip) }.close();
	}
}
