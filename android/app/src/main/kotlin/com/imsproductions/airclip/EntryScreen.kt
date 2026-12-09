package com.imsproductions.airclip

import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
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
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.launch

/** One entry in full. A locked one asks for its password, and stays locked. */
@Composable
fun EntryScreen(model: AppModel, id: String) {
	val context = LocalContext.current
	val scope = rememberCoroutineScope()
	val entry = model.entries.firstOrNull { it.id == id }
	var text by remember(id) { mutableStateOf<String?>(null) }
	var password by remember(id) { mutableStateOf("") }
	var unlocking by remember(id) { mutableStateOf(false) }
	var error by remember(id) { mutableStateOf<String?>(null) }
	var failures by remember(id) { mutableStateOf(0) }
	var focusAction by remember(id) { mutableStateOf<EntryAction?>(null) }
	var focusPassword by remember(id) { mutableStateOf(false) }

	suspend fun read() {
		error = null
		try {
			text = model.client.text(id, password)
			password = ""
		} catch (failure: CoreException) {
			error = failure.message
			failures += 1
		}
	}

	fun unlock() {
		if (unlocking) return
		scope.launch {
			unlocking = true
			read()
			unlocking = false
		}
	}

	// Plaintext goes when the entry is deleted or becomes locked while it is open.
	LaunchedEffect(id, entry?.isLocked) {
		text = null
		if (entry?.isLocked == false) read()
	}
	LifecycleEventEffect(Lifecycle.Event.ON_STOP) {
		if (entry?.isLocked == true) text = null
	}
	LaunchedEffect(model.closedAction) {
		val closed = model.closedAction ?: return@LaunchedEffect
		model.closedAction = null
		// Locking removes its own button.
		val available = entry != null && closed in EntryAction.available(entry)
		if (available) focusAction = closed else focusPassword = true
	}

	FormScreen(
		title = entry?.name ?: stringResource(R.string.entry_title),
		onBack = model::closeEntry,
	) {
		if (entry == null) {
			val deleted = stringResource(R.string.entry_deleted)
			// It replaces whatever was being read, which the screen reader does not say by itself.
			LaunchedEffect(Unit) { model.announce(deleted) }
			Text(deleted)
			return@FormScreen
		}
		val shown = text
		if (shown == null) {
			error?.let { ErrorRow(it, failures) }
		}
		entry.details(context)?.let {
			Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
		}
		if (shown == null && entry.isLocked) {
			PasswordField(
				value = password,
				onValueChange = { password = it },
				label = stringResource(R.string.entry_password),
				onSubmit = ::unlock,
				modifier = Modifier.takesFocus(focusPassword, interactive = true, onFocused = { focusPassword = false }),
			)
			Button(onClick = ::unlock, enabled = !unlocking) { Text(stringResource(R.string.unlock)) }
			WorkingRow(if (unlocking) stringResource(R.string.unlocking) else null)
		}
		if (shown != null || entry.isLocked) {
			// Above the text, so they can be reached without reading through it.
			Actions(entry, focusAction, onFocused = { focusAction = null }) { action ->
				model.perform(action, entry, shown)
			}
		}
		if (shown != null) {
			SelectionContainer {
				Text(
					shown,
					modifier = Modifier.takesFocus(entry.isLocked),
				)
			}
		} else if (!entry.isLocked && error == null) {
			CircularProgressIndicator(Modifier.clearAndSetSemantics { })
			Text(stringResource(R.string.opening_entry))
		}
	}
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Actions(entry: Entry, focus: EntryAction?, onFocused: () -> Unit, perform: (EntryAction) -> Unit) {
	FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
		EntryAction.available(entry).forEach { action ->
			OutlinedButton(
				onClick = { perform(action) },
				modifier = Modifier.takesFocus(focus == action, interactive = true, onFocused = onFocused),
			) {
				Text(stringResource(action.label))
			}
		}
	}
}
