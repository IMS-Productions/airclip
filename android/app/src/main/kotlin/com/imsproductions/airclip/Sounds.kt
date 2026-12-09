package com.imsproductions.airclip

import android.content.Context
import android.media.AudioAttributes
import android.media.SoundPool
import android.util.Log

/** The desktop client's interface sounds. */
enum class Sound(val file: String) {
	Paired("authsuccess"),
	NewEntry("clipsync"),
	Connected("connected"),
	Deleted("delete"),
}

/** Loads in the background and returns at once from `play`, so the screen never waits for audio. */
class Sounds(context: Context) {
	private val pool = SoundPool.Builder()
		.setMaxStreams(2)
		.setAudioAttributes(
			AudioAttributes.Builder()
				.setUsage(AudioAttributes.USAGE_ASSISTANCE_SONIFICATION)
				.setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
				.build(),
		)
		.build()
	private val ids = Sound.entries.associateWith { sound ->
		try {
			context.assets.openFd("sounds/${sound.file}.mp3").use { pool.load(it, 1) }
		} catch (error: Exception) {
			Log.w("airclip", "Could not load a sound", error)
			0
		}
	}

	fun play(sound: Sound) {
		ids[sound]?.takeIf { it != 0 }?.let { pool.play(it, 1f, 1f, 1, 0, 1f) }
	}
}
