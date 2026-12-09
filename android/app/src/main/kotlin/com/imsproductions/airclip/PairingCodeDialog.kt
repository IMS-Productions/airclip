package com.imsproductions.airclip

import android.text.format.DateFormat
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontFamily
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.Date

private enum class Step { Requesting, SignIn, CreatePassword, Issued, Expired }

private data class Issued(val code: String, val expires: Long)

/** Issues a one-time code for pairing another device, signing in first if that is needed. */
@Composable
fun PairingCodeDialog(model: AppModel, onClose: () -> Unit) {
	val context = LocalContext.current
	val scope = rememberCoroutineScope()
	var step by remember { mutableStateOf(Step.Requesting) }
	var issued by remember { mutableStateOf<Issued?>(null) }
	var password by remember { mutableStateOf("") }
	var confirmation by remember { mutableStateOf("") }
	var working by remember { mutableStateOf(false) }
	var error by remember { mutableStateOf<String?>(null) }
	var failures by remember { mutableStateOf(0) }
	val expired = stringResource(R.string.code_expired)

	fun request() {
		if (working) return
		scope.launch {
			working = true
			error = null
			// Measured from before the request, so it is never later than the server's deadline.
			val started = System.currentTimeMillis()
			try {
				var secret: String? = null
				if (step == Step.SignIn || step == Step.CreatePassword) {
					if (password.isEmpty()) throw CoreException(CoreException.Kind.Other, model.string(R.string.enter_master_password))
					if (step == Step.CreatePassword && password != confirmation) {
						throw CoreException(CoreException.Kind.Other, model.string(R.string.passwords_differ))
					}
					secret = password
				}
				val reply = model.client.pairingCode(secret, create = step == Step.CreatePassword)
				password = ""
				confirmation = ""
				model.keepOut(reply.code)
				issued = Issued(reply.code, started + reply.expiresIn * 1000)
				step = Step.Issued
			} catch (failure: CoreException) {
				when (failure.kind) {
					CoreException.Kind.SignIn -> step = Step.SignIn
					CoreException.Kind.NotSetUp -> step = Step.CreatePassword
					CoreException.Kind.AlreadySetUp -> {
						step = Step.SignIn
						error = failure.message
						failures += 1
					}
					CoreException.Kind.Other -> {
						error = failure.message
						failures += 1
					}
				}
			} finally {
				working = false
			}
		}
	}

	LaunchedEffect(Unit) { request() }
	LaunchedEffect(issued) {
		val current = issued ?: return@LaunchedEffect
		delay((current.expires - System.currentTimeMillis()).coerceAtLeast(0))
		step = Step.Expired
		model.announce(expired)
	}

	FullScreenDialog(onDismiss = onClose) {
		FormScreen(
			title = stringResource(R.string.code_title),
			actions = { TextButton(onClick = onClose) { Text(stringResource(R.string.close)) } },
		) {
			error?.let { ErrorRow(it, failures) }
			when (step) {
				Step.Requesting -> if (error != null) {
					Button(onClick = ::request) { Text(stringResource(R.string.try_again)) }
				}
				Step.SignIn -> {
					PasswordField(password, { password = it }, stringResource(R.string.master_password), onSubmit = ::request)
					Button(onClick = ::request, enabled = !working) { Text(stringResource(R.string.generate_code_button)) }
				}
				Step.CreatePassword -> {
					PasswordField(password, { password = it }, stringResource(R.string.new_master_password))
					PasswordField(confirmation, { confirmation = it }, stringResource(R.string.confirm_master_password), onSubmit = ::request)
					Text(stringResource(R.string.no_master_password_note), style = MaterialTheme.typography.bodySmall)
					Button(onClick = ::request, enabled = !working) { Text(stringResource(R.string.set_password_and_generate)) }
				}
				Step.Issued -> issued?.let { current ->
					val spokenCode = current.code.toList().joinToString(" ")
					Text(
						current.code,
						style = MaterialTheme.typography.displayMedium.copy(fontFamily = FontFamily.Monospace),
						// Digit by digit, not as one large number.
						modifier = Modifier
							.takesFocus(true, current)
							.clearAndSetSemantics { contentDescription = spokenCode },
					)
					Text(stringResource(R.string.code_expires, DateFormat.getTimeFormat(context).format(Date(current.expires))))
					Button(onClick = { model.copy(current.code, secret = true, message = model.string(R.string.code_copied)) }) {
						Text(stringResource(R.string.copy_code))
					}
				}
				Step.Expired -> {
					Text(expired)
					// The code that had focus is gone.
					OutlinedButton(onClick = ::request, enabled = !working, modifier = Modifier.takesFocus(true, interactive = true)) {
						Text(stringResource(R.string.generate_new_code))
					}
				}
			}
			WorkingRow(if (working) stringResource(R.string.generating_code) else null)
		}
	}
}
