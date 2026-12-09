package com.imsproductions.airclip

import android.content.Context
import android.text.format.DateFormat
import androidx.compose.foundation.focusable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.input.KeyboardActionHandler
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import java.util.Date

/**
 * Moves focus here when `request` is true, and again whenever `key` changes while it is. TalkBack
 * follows input focus, so the node is made focusable once it is a target. An `interactive` node,
 * such as a button or field, already has a focus target; it is only allowed to take focus in touch
 * mode, so Enter and Space reach it and Tab does not stop on it twice. Put this before its click
 * handling.
 */
@Composable
fun Modifier.takesFocus(request: Boolean, key: Any? = null, interactive: Boolean = false, onFocused: () -> Unit = {}): Modifier {
	val requester = remember { FocusRequester() }
	var target by remember { mutableStateOf(false) }
	LaunchedEffect(request, key) {
		if (request) {
			target = true
			// Lets a closing dialog or a new screen settle first, or the move is lost.
			delay(150)
			try {
				requester.requestFocus()
			} catch (_: IllegalStateException) {
				// Left the screen before it could take focus.
			}
			onFocused()
		}
	}
	return when {
		!target -> this
		interactive -> focusRequester(requester).focusProperties { canFocus = true }
		else -> focusRequester(requester).focusable()
	}
}

/** Spoken once, as "Error:" and the message. By default takes focus; a new `failures` count takes it again. */
@Composable
fun ErrorRow(message: String, failures: Int = 0, takesFocus: Boolean = true) {
	val spoken = stringResource(R.string.error_spoken, message)
	Row(
		modifier = Modifier
			.fillMaxWidth()
			.takesFocus(takesFocus, failures)
			.clearAndSetSemantics { contentDescription = spoken }
			.padding(vertical = 8.dp),
		horizontalArrangement = Arrangement.spacedBy(12.dp),
		verticalAlignment = Alignment.CenterVertically,
	) {
		Icon(Icons.Default.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error)
		Text(message, color = MaterialTheme.colorScheme.error)
	}
}

/** Shows what is running and says it once when it starts. */
@Composable
fun WorkingRow(description: String?) {
	if (description == null) return
	val view = LocalView.current
	LaunchedEffect(description) {
		@Suppress("DEPRECATION") // Still the most dependable way to speak a passing message.
		view.announceForAccessibility(description)
	}
	Row(
		modifier = Modifier.fillMaxWidth().padding(vertical = 8.dp),
		horizontalArrangement = Arrangement.spacedBy(12.dp),
		verticalAlignment = Alignment.CenterVertically,
	) {
		CircularProgressIndicator(Modifier.size(24.dp).clearAndSetSemantics { })
		Text(description)
	}
}

/**
 * A masked field with a real label. The last field of a form submits with the keyboard's action key.
 * Callers keep the text as a String, so this mirrors it to and from the field's own state.
 */
@Composable
fun PasswordField(
	value: String,
	onValueChange: (String) -> Unit,
	label: String,
	modifier: Modifier = Modifier,
	error: String? = null,
	onSubmit: (() -> Unit)? = null,
) {
	val state = rememberTextFieldState(value)
	val currentOnValueChange by rememberUpdatedState(onValueChange)
	LaunchedEffect(value) {
		if (state.text.toString() != value) state.setTextAndPlaceCursorAtEnd(value)
	}
	LaunchedEffect(state) {
		snapshotFlow { state.text.toString() }.collect { currentOnValueChange(it) }
	}
	OutlinedSecureTextField(
		state = state,
		label = { Text(label) },
		isError = error != null,
		supportingText = error?.let { { Text(it) } },
		keyboardOptions = KeyboardOptions(
			keyboardType = KeyboardType.Password,
			imeAction = if (onSubmit != null) ImeAction.Go else ImeAction.Next,
		),
		onKeyboardAction = onSubmit?.let { submit -> KeyboardActionHandler { submit() } },
		modifier = modifier.fillMaxWidth(),
	)
}

/** When and where the entry was added, as far as that is known. */
fun Entry.details(context: Context): String? {
	val time = addedAt?.let {
		val date = Date(it * 1000)
		"${DateFormat.getMediumDateFormat(context).format(date)} ${DateFormat.getTimeFormat(context).format(date)}"
	}
	val origin = device ?: if (local) context.getString(R.string.this_device) else null
	return when {
		time != null && origin != null -> context.getString(R.string.added_at_on, time, origin)
		time != null -> context.getString(R.string.added_at, time)
		origin != null -> context.getString(R.string.added_on, origin)
		else -> null
	}
}
