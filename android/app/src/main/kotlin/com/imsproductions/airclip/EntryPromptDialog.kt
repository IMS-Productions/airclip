package com.imsproductions.airclip

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.launch

/** The name for a rename, a new password for a lock, or the password for copying a locked entry. */
@Composable
fun EntryPromptDialog(model: AppModel, prompt: EntryPrompt) {
	val scope = rememberCoroutineScope()
	var name by remember(prompt) { mutableStateOf(prompt.entry.name.orEmpty()) }
	var password by remember(prompt) { mutableStateOf("") }
	var confirmation by remember(prompt) { mutableStateOf("") }
	var working by remember(prompt) { mutableStateOf(false) }
	var error by remember(prompt) { mutableStateOf<String?>(null) }
	var failures by remember(prompt) { mutableStateOf(0) }
	val mismatch = stringResource(R.string.passwords_differ)

	fun confirm() {
		if (working) return
		scope.launch {
			working = true
			error = null
			try {
				when (prompt.kind) {
					EntryPrompt.Kind.Rename -> model.rename(prompt.entry, name)
					EntryPrompt.Kind.Lock -> {
						if (password != confirmation) throw CoreException(CoreException.Kind.Other, mismatch)
						model.lock(prompt.entry, password)
					}
					EntryPrompt.Kind.Copy -> model.copy(model.client.text(prompt.entry.id, password), secret = true)
				}
				model.closePrompt()
			} catch (failure: CoreException) {
				error = failure.message
				failures += 1
			} finally {
				working = false
			}
		}
	}

	val (title, confirmLabel, progress) = when (prompt.kind) {
		EntryPrompt.Kind.Rename -> Triple(R.string.rename_title, R.string.action_rename, R.string.saving)
		EntryPrompt.Kind.Lock -> Triple(R.string.lock_title, R.string.action_lock, R.string.locking)
		EntryPrompt.Kind.Copy -> Triple(R.string.locked_entry_title, R.string.action_copy, R.string.unlocking)
	}
	AlertDialog(
		onDismissRequest = { if (!working) model.closePrompt() },
		properties = DialogProperties(dismissOnClickOutside = false),
		title = { Text(stringResource(title)) },
		text = {
			Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
				error?.let { ErrorRow(it, failures) }
				when (prompt.kind) {
					EntryPrompt.Kind.Rename -> OutlinedTextField(
						value = name,
						onValueChange = { name = it },
						label = { Text(stringResource(R.string.name_label)) },
						supportingText = { Text(stringResource(R.string.rename_note)) },
						singleLine = true,
						keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
						keyboardActions = KeyboardActions(onDone = { confirm() }),
						modifier = Modifier.fillMaxWidth(),
					)
					EntryPrompt.Kind.Lock -> {
						PasswordField(password, { password = it }, stringResource(R.string.password_label))
						PasswordField(confirmation, { confirmation = it }, stringResource(R.string.confirm_password_label), onSubmit = ::confirm)
						Text(stringResource(R.string.lock_note), style = MaterialTheme.typography.bodySmall)
					}
					EntryPrompt.Kind.Copy -> {
						PasswordField(password, { password = it }, stringResource(R.string.entry_password), onSubmit = ::confirm)
						Text(stringResource(R.string.stays_locked_note), style = MaterialTheme.typography.bodySmall)
					}
				}
				WorkingRow(if (working) stringResource(progress) else null)
			}
		},
		confirmButton = {
			TextButton(onClick = ::confirm, enabled = !working) { Text(stringResource(confirmLabel)) }
		},
		dismissButton = {
			TextButton(onClick = model::closePrompt, enabled = !working) { Text(stringResource(R.string.cancel)) }
		},
	)
}
