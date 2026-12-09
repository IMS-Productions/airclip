package com.imsproductions.airclip

/** The Rust client, in crates/airclip-android. Calls block, so keep them off the main thread. */
internal object Bridge {
	init {
		System.loadLibrary("airclip_android")
	}

	@JvmStatic external fun create(): Long

	/** Takes a JSON request and returns {"ok": ...} or {"error": {...}}. */
	@JvmStatic external fun call(client: Long, request: String): String?

	/** Stops sync and releases the client. No call may be running or follow. */
	@JvmStatic external fun free(client: Long)
}
