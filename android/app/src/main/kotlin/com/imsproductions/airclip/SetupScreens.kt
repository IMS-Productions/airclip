package com.imsproductions.airclip

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp

/** The server address, then pairing. */
@Composable
fun SetupFlow(model: SetupModel) {
	if (model.showsPairing) {
		BackHandler(enabled = model.working == null) {
			model.showsPairing = false
			model.clearError()
		}
		FormScreen(
			title = stringResource(R.string.pair_title),
			onBack = if (model.working == null) {
				{
					model.showsPairing = false
					model.clearError()
				}
			} else {
				null
			},
		) {
			PairContent(model)
		}
	} else {
		FormScreen(title = stringResource(R.string.connect_title)) {
			AddressContent(model)
		}
	}
}

/** A titled screen with a scrolling form, and a Back button when `onBack` is given. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FormScreen(
	title: String,
	onBack: (() -> Unit)? = null,
	actions: @Composable () -> Unit = {},
	content: @Composable ColumnScope.() -> Unit,
) {
	Scaffold(
		modifier = Modifier.semantics { paneTitle = title },
		topBar = {
			TopAppBar(
				title = { Text(title, Modifier.semantics { heading() }) },
				navigationIcon = {
					if (onBack != null) {
						IconButton(onClick = onBack) {
							Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
						}
					}
				},
				actions = { actions() },
			)
		},
	) { padding ->
		Column(
			modifier = Modifier
				.fillMaxSize()
				.padding(padding)
				.imePadding()
				.verticalScroll(rememberScrollState())
				.padding(16.dp),
			verticalArrangement = Arrangement.spacedBy(12.dp),
			content = content,
		)
	}
}

@Composable
private fun ColumnScope.AddressContent(model: SetupModel) {
	model.error?.let { ErrorRow(it, model.failures) }
	OutlinedTextField(
		value = model.host,
		onValueChange = { model.host = it },
		label = { Text(stringResource(R.string.host_label)) },
		placeholder = { Text(stringResource(R.string.host_placeholder)) },
		isError = model.errorField == SetupModel.Field.Host,
		supportingText = model.fieldError(SetupModel.Field.Host)?.let { { Text(it) } },
		singleLine = true,
		keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false, imeAction = ImeAction.Next),
		modifier = Modifier.fillMaxWidth(),
	)
	OutlinedTextField(
		value = model.port,
		onValueChange = { model.port = it },
		label = { Text(stringResource(R.string.port_label)) },
		supportingText = { Text(stringResource(R.string.https_note)) },
		singleLine = true,
		keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Go),
		keyboardActions = KeyboardActions(onGo = { model.connect() }),
		modifier = Modifier.fillMaxWidth(),
	)
	Button(onClick = { model.connect() }, enabled = model.working == null) {
		Text(stringResource(R.string.connect))
	}
	WorkingRow(model.working)
}

/** Pairs with the checked server, during setup and when pairing again. */
@Composable
fun ColumnScope.PairContent(model: SetupModel) {
	model.error?.let { ErrorRow(it, model.failures) }
	WorkingRow(model.working)
	val server = model.server
	if (server == null) {
		if (model.error != null) {
			Button(onClick = { model.connect() }, enabled = model.working == null) {
				Text(stringResource(R.string.try_again))
			}
		}
		return
	}
	if (server.passwordSet) {
		PasswordField(
			value = model.password,
			onValueChange = { model.password = it },
			label = stringResource(R.string.master_password),
			error = model.fieldError(SetupModel.Field.Password),
			onSubmit = { model.pair(PairMethod.Password) },
		)
		Button(onClick = { model.pair(PairMethod.Password) }, enabled = model.working == null) {
			Text(stringResource(R.string.sign_in_and_pair))
		}
	} else {
		PasswordField(
			value = model.password,
			onValueChange = { model.password = it },
			label = stringResource(R.string.new_master_password),
			error = model.fieldError(SetupModel.Field.Password),
		)
		PasswordField(
			value = model.confirmation,
			onValueChange = { model.confirmation = it },
			label = stringResource(R.string.confirm_master_password),
			error = model.fieldError(SetupModel.Field.Confirmation),
			onSubmit = { model.pair(PairMethod.NewPassword) },
		)
		Text(stringResource(R.string.no_master_password_note), style = MaterialTheme.typography.bodySmall)
		Button(onClick = { model.pair(PairMethod.NewPassword) }, enabled = model.working == null) {
			Text(stringResource(R.string.set_password_and_pair))
		}
	}
	OutlinedTextField(
		value = model.code,
		onValueChange = { model.code = it },
		label = { Text(stringResource(R.string.one_time_code)) },
		supportingText = { Text(model.fieldError(SetupModel.Field.Code) ?: stringResource(R.string.code_note)) },
		isError = model.errorField == SetupModel.Field.Code,
		singleLine = true,
		keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Go),
		keyboardActions = KeyboardActions(onGo = { model.pair(PairMethod.Code) }),
		modifier = Modifier.fillMaxWidth(),
	)
	OutlinedButton(onClick = { model.pair(PairMethod.Code) }, enabled = model.working == null) {
		Text(stringResource(R.string.pair_with_code))
	}
}
