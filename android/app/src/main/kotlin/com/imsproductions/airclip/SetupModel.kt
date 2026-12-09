package com.imsproductions.airclip

import android.content.Context
import android.os.Build
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.edit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** The state of setup, and of pairing again with the saved server. */
class SetupModel(private val app: AppModel, private val saved: String? = null) {
	private val preferences = app.context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE)

	var host by mutableStateOf(preferences.getString(HOST_KEY, "").orEmpty())
	var port by mutableStateOf(preferences.getString(PORT_KEY, "443").orEmpty())
	var password by mutableStateOf("")
	var confirmation by mutableStateOf("")
	var code by mutableStateOf("")
	var showsPairing by mutableStateOf(false)

	var server by mutableStateOf<ServerInfo?>(null)
		private set
	var working by mutableStateOf<String?>(null)
		private set
	var error by mutableStateOf<String?>(null)
		private set
	/** The field the error is about, if it is about one. */
	var errorField by mutableStateOf<Field?>(null)
		private set
	/** Counts failures, so a repeated message still takes focus. */
	var failures by mutableStateOf(0)
		private set

	private var checked: Server? = null

	val isPairingAgain get() = saved != null

	fun fieldError(field: Field): String? = error?.takeIf { errorField == field }

	enum class Field { Host, Password, Confirmation, Code }

	private class FieldFailure(val field: Field, message: String) : Exception(message)

	fun clearError() {
		error = null
		errorField = null
	}

	fun connect() = perform(app.string(R.string.connecting_progress)) {
		val target = if (saved != null) {
			if (!app.allowLocalNetwork(app.serverHost())) fail(R.string.local_network_denied, Field.Host)
			Server.Saved(saved)
		} else {
			if (host.isBlank()) fail(R.string.enter_host, Field.Host)
			if (!app.allowLocalNetwork(host)) fail(R.string.local_network_denied, Field.Host)
			Server.Entered(host.trim(), port)
		}
		server = app.client.checkServer(target)
		checked = target
		if (saved == null) {
			preferences.edit {
				putString(HOST_KEY, host.trim())
				putString(PORT_KEY, port)
			}
			showsPairing = true
		}
	}

	fun pair(method: PairMethod) {
		val target = checked ?: return
		perform(app.string(R.string.pairing_progress)) {
			val credential = app.client.pair(target, method, secret(method), deviceName())
			if (method == PairMethod.Code) {
				app.sounds.play(Sound.Paired)
			}
			if (isPairingAgain) {
				app.finishPairingAgain(credential)
			} else {
				app.finishSetup(credential)
			}
		}
	}

	private fun secret(method: PairMethod): String = when (method) {
		PairMethod.Code -> code.trim().ifEmpty { fail(R.string.enter_code, Field.Code) }
		PairMethod.Password -> password.ifEmpty { fail(R.string.enter_master_password, Field.Password) }
		PairMethod.NewPassword -> {
			if (password != confirmation) fail(R.string.passwords_differ, Field.Confirmation)
			password.ifEmpty { fail(R.string.enter_new_master_password, Field.Password) }
		}
	}

	private fun fail(message: Int, field: Field): Nothing = throw FieldFailure(field, app.string(message))

	private fun deviceName(): String =
		Settings.Global.getString(app.context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
			?: "${Build.MANUFACTURER} ${Build.MODEL}"

	private fun perform(description: String, action: suspend () -> Unit) {
		if (working != null) return
		working = description
		clearError()
		app.scope.launch {
			try {
				action()
			} catch (cancelled: CancellationException) {
				throw cancelled
			} catch (failure: Exception) {
				// The server was set up, or reset, since it was checked.
				val kind = (failure as? CoreException)?.kind
				val info = server
				if (kind != null && kind != CoreException.Kind.Other && info != null) {
					server = info.copy(passwordSet = kind == CoreException.Kind.AlreadySetUp)
					password = ""
					confirmation = ""
				}
				error = failure.message
				errorField = (failure as? FieldFailure)?.field
				failures += 1
			} finally {
				working = null
			}
		}
	}

	companion object {
		const val PREFERENCES = "setup"
		const val HOST_KEY = "serverHost"
		const val PORT_KEY = "serverPort"
	}
}
