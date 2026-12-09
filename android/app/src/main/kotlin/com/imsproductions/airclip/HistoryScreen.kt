package com.imsproductions.airclip

import android.content.ClipboardManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.paneTitle
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

/** History, or the entry open over it, and the dialogs either can raise. */
@Composable
fun HistoryRoot(model: AppModel) {
	// Kept here, so returning from an entry finds the list where it was.
	val listState = rememberLazyListState()
	var showsCode by rememberSaveable { mutableStateOf(false) }
	var codeButtonToFocus by remember { mutableStateOf(false) }
	val open = model.openEntry
	if (open != null) {
		BackHandler { model.closeEntry() }
		EntryScreen(model, open)
	} else {
		HistoryScreen(
			model,
			listState,
			onShowCode = { showsCode = true },
			codeButtonToFocus = codeButtonToFocus,
			onCodeButtonFocused = { codeButtonToFocus = false },
		)
	}

	model.deleting?.let { entry -> DeleteDialog(model, entry) }
	model.prompt?.let { prompt -> EntryPromptDialog(model, prompt) }
	model.actionError?.let { error ->
		AlertDialog(
			onDismissRequest = model::dismissError,
			title = { Text(stringResource(R.string.error_title)) },
			text = { Text(error) },
			confirmButton = { TextButton(onClick = model::dismissError) { Text(stringResource(R.string.ok)) } },
		)
	}
	if (showsCode) {
		PairingCodeDialog(model, onClose = {
			showsCode = false
			codeButtonToFocus = true
		})
	}
	model.pairingAgain?.let { setup ->
		LaunchedEffect(setup) { setup.connect() }
		FullScreenDialog(onDismiss = { if (setup.working == null) model.cancelPairingAgain() }) {
			FormScreen(
				title = stringResource(R.string.pair_title),
				actions = {
					TextButton(onClick = model::cancelPairingAgain, enabled = setup.working == null) {
						Text(stringResource(R.string.cancel))
					}
				},
			) {
				PairContent(setup)
			}
		}
	}
}

/** A dialog that covers the screen, for forms with several steps. */
@Composable
fun FullScreenDialog(onDismiss: () -> Unit, content: @Composable () -> Unit) {
	Dialog(
		onDismissRequest = onDismiss,
		properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
	) {
		content()
	}
}

@Composable
private fun DeleteDialog(model: AppModel, entry: Entry) {
	val shown = (entry.name ?: entry.preview ?: stringResource(R.string.locked)).take(60)
	AlertDialog(
		onDismissRequest = model::cancelDelete,
		title = { Text(stringResource(R.string.delete_title)) },
		text = { Text(stringResource(R.string.delete_message, shown)) },
		confirmButton = { TextButton(onClick = { model.delete(entry) }) { Text(stringResource(R.string.action_delete)) } },
		dismissButton = { TextButton(onClick = model::cancelDelete) { Text(stringResource(R.string.cancel)) } },
	)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HistoryScreen(
	model: AppModel,
	listState: LazyListState,
	onShowCode: () -> Unit,
	codeButtonToFocus: Boolean,
	onCodeButtonFocused: () -> Unit,
) {
	val title = stringResource(R.string.history_title)
	Scaffold(
		modifier = Modifier.semantics { paneTitle = title },
		topBar = {
			TopAppBar(
				title = { Text(title, Modifier.semantics { heading() }) },
				actions = {
					IconButton(
						onClick = onShowCode,
						modifier = Modifier.takesFocus(codeButtonToFocus, interactive = true, onFocused = onCodeButtonFocused),
					) {
						Icon(Icons.Default.Add, contentDescription = stringResource(R.string.generate_code))
					}
				},
			)
		},
	) { padding ->
		Column(Modifier.fillMaxSize().padding(padding)) {
			// Its own space above the list, so it stays in reach however far the history is scrolled.
			Status(model)
			HorizontalDivider()
			HistoryList(model, listState, Modifier.weight(1f))
		}
	}
}

@Composable
private fun Status(model: AppModel) {
	val context = LocalContext.current
	val sync = model.sync
	val text = model.statusText(sync)
	val icon = when (sync) {
		SyncState.Connecting, SyncState.Syncing -> Icons.Default.Refresh
		SyncState.Connected -> Icons.Default.CheckCircle
		else -> Icons.Default.Warning
	}
	Column(
		modifier = Modifier.fillMaxWidth().padding(16.dp),
		verticalArrangement = Arrangement.spacedBy(8.dp),
	) {
		Row(
			// Only after pairing; on relaunch the screen reader chooses where to start.
			modifier = Modifier
				.takesFocus(model.statusToFocus, onFocused = { model.statusToFocus = false })
				.clearAndSetSemantics { contentDescription = text },
			horizontalArrangement = Arrangement.spacedBy(12.dp),
			verticalAlignment = Alignment.CenterVertically,
		) {
			Icon(icon, contentDescription = null)
			Text(text)
		}
		if (sync.needsPairing) {
			Button(
				onClick = model::startPairingAgain,
				modifier = Modifier.takesFocus(model.pairAgainToFocus, interactive = true, onFocused = { model.pairAgainToFocus = false }),
			) {
				Text(stringResource(R.string.pair_again))
			}
		} else if (sync is SyncState.Failed) {
			Button(onClick = model::retrySync) { Text(stringResource(R.string.try_again)) }
		}
		// Found by a background check, so it must not take focus from the list.
		model.historyError?.let { ErrorRow(it, takesFocus = false) }
		OutlinedButton(
			onClick = {
				val clip = context.getSystemService(ClipboardManager::class.java).primaryClip
				model.paste(clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString())
			},
			modifier = Modifier.takesFocus(model.pasteToFocus, interactive = true, onFocused = { model.pasteToFocus = false }),
		) {
			Text(stringResource(R.string.paste_clipboard))
		}
	}
}

@Composable
private fun HistoryList(model: AppModel, listState: LazyListState, modifier: Modifier) {
	val entries = model.entries
	// At the top, new entries come into view. Further down, the list holds the first visible row by its key.
	// Checked in composition, once per new list, so the scroll applies to the layout that first shows it.
	val shown = remember { arrayOfNulls<List<Entry>>(1) }
	if (shown[0] !== entries) {
		shown[0] = entries
		// Not observed, or every scrolled pixel would recompose the list.
		@Suppress("FrequentlyChangingValue")
		val atTop = Snapshot.withoutReadObservation {
			listState.firstVisibleItemIndex == 0 && listState.firstVisibleItemScrollOffset == 0
		}
		if (atTop) listState.requestScrollToItem(0)
	}
	val target = model.entryToFocus
	LaunchedEffect(target, entries) {
		val index = entries.indexOfFirst { it.id == target }
		if (index < 0) {
			model.entryToFocus = null
		} else if (listState.layoutInfo.visibleItemsInfo.none { it.index == index }) {
			listState.scrollToItem(index)
		}
	}
	LazyColumn(state = listState, modifier = modifier.fillMaxWidth()) {
		if (entries.isEmpty()) {
			item(key = "empty") {
				Text(
					text = stringResource(
						when (model.sync) {
							SyncState.Connecting, SyncState.Syncing -> R.string.loading_history
							SyncState.Connected -> R.string.no_entries
							else -> R.string.no_saved_history
						},
					),
					color = MaterialTheme.colorScheme.onSurfaceVariant,
					modifier = Modifier.fillMaxWidth().padding(16.dp),
				)
			}
		}
		items(entries, key = { it.id }) { entry ->
			EntryRow(
				entry = entry,
				focus = entry.id == target,
				onFocused = { model.entryToFocus = null },
				refocus = { model.entryToFocus = entry.id },
				open = { model.openEntry = entry.id },
				perform = { action -> model.perform(action, entry) },
			)
			HorizontalDivider()
		}
	}
}

/**
 * One stop for the screen reader: the text, then when and where it was added. Opening is the
 * default action; Copy, Rename, Lock and Delete are in the actions menu and the long-press menu,
 * which the Menu key and Shift+F10 also open.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun EntryRow(
	entry: Entry,
	focus: Boolean,
	onFocused: () -> Unit,
	refocus: () -> Unit,
	open: () -> Unit,
	perform: (EntryAction) -> Unit,
) {
	val context = LocalContext.current
	var menu by remember { mutableStateOf(false) }
	val actions = EntryAction.available(entry)
	val labels = actions.map { stringResource(it.label) }
	val preview = entry.preview ?: stringResource(R.string.locked)
	val title = entry.name?.let { stringResource(R.string.named_entry, it, preview) } ?: preview
	val details = entry.details(context)
	Box {
		Row(
			modifier = Modifier
				.fillMaxWidth()
				.takesFocus(focus, interactive = true, onFocused = onFocused)
				.onPreviewKeyEvent { event ->
					val opens = event.key == Key.Menu || (event.key == Key.F10 && event.isShiftPressed)
					if (opens && event.type == KeyEventType.KeyDown) menu = true
					opens
				}
				.combinedClickable(
					role = Role.Button,
					onClickLabel = stringResource(R.string.open_label),
					onLongClickLabel = stringResource(R.string.show_actions),
					onLongClick = { menu = true },
					onClick = open,
				)
				.semantics {
					customActions = actions.mapIndexed { index, action ->
						CustomAccessibilityAction(labels[index]) {
							perform(action)
							true
						}
					}
				}
				.padding(horizontal = 16.dp, vertical = 12.dp),
			horizontalArrangement = Arrangement.spacedBy(12.dp),
			verticalAlignment = Alignment.CenterVertically,
		) {
			// "Locked" is in the text already.
			if (entry.isLocked) Icon(Icons.Default.Lock, contentDescription = null)
			Column(Modifier.weight(1f)) {
				// Cut off on screen, but read in full.
				Text(title, maxLines = 2, overflow = TextOverflow.Ellipsis)
				details?.let {
					Text(
						it,
						style = MaterialTheme.typography.bodySmall,
						color = MaterialTheme.colorScheme.onSurfaceVariant,
						maxLines = 2,
						overflow = TextOverflow.Ellipsis,
					)
				}
			}
		}
		DropdownMenu(
			expanded = menu,
			onDismissRequest = {
				menu = false
				refocus()
			},
		) {
			actions.forEachIndexed { index, action ->
				DropdownMenuItem(
					text = { Text(labels[index]) },
					onClick = {
						menu = false
						perform(action)
						// The other actions open a form or dialog that returns focus when it closes.
						if (action == EntryAction.Copy && !entry.isLocked) refocus()
					},
				)
			}
		}
	}
}
