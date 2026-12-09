package com.imsproductions.airclip

import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp

class MainActivity : ComponentActivity() {
	override fun onCreate(savedInstanceState: Bundle?) {
		enableEdgeToEdge()
		super.onCreate(savedInstanceState)
		val model = (application as AirClipApplication).model
		setContent {
			AirClipTheme {
				Surface(Modifier.fillMaxSize()) {
					Root(model)
				}
			}
		}
	}
}

@Composable
private fun AirClipTheme(content: @Composable () -> Unit) {
	val dark = isSystemInDarkTheme()
	val context = LocalContext.current
	val colors = when {
		Build.VERSION.SDK_INT >= 31 && dark -> dynamicDarkColorScheme(context)
		Build.VERSION.SDK_INT >= 31 -> dynamicLightColorScheme(context)
		dark -> darkColorScheme()
		else -> lightColorScheme()
	}
	MaterialTheme(colorScheme = colors, content = content)
}

@Composable
private fun Root(model: AppModel) {
	val view = LocalView.current
	val localNetwork = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission(), model::answerLocalNetwork)
	LaunchedEffect(model.localNetworkRequest) {
		if (model.localNetworkRequest != null) localNetwork.launch(LocalNetwork.PERMISSION)
	}
	LaunchedEffect(model) {
		model.spoken.collect { message ->
			@Suppress("DEPRECATION") // Still the most dependable way to speak a passing message.
			view.announceForAccessibility(message)
		}
	}
	when (val screen = model.screen) {
		AppModel.Screen.Opening -> Column(
			modifier = Modifier.fillMaxSize().safeDrawingPadding(),
			verticalArrangement = Arrangement.Center,
			horizontalAlignment = Alignment.CenterHorizontally,
		) {
			CircularProgressIndicator(Modifier.clearAndSetSemantics { })
			Text(stringResource(R.string.opening_history), Modifier.padding(16.dp))
		}
		AppModel.Screen.Setup -> SetupFlow(remember(model) { SetupModel(model) })
		AppModel.Screen.History -> HistoryRoot(model)
		is AppModel.Screen.Failed -> Column(
			modifier = Modifier.fillMaxSize().safeDrawingPadding().padding(16.dp),
			verticalArrangement = Arrangement.spacedBy(12.dp),
		) {
			ErrorRow(screen.message)
			Button(onClick = model::launch) { Text(stringResource(R.string.try_again)) }
			OutlinedButton(onClick = model::setUpAgain) { Text(stringResource(R.string.set_up_again)) }
		}
	}
}
