package com.imsproductions.airclip

import android.app.Application
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import androidx.annotation.StringRes
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

/** Where sync stands, as the history screen reports it. */
sealed interface SyncState {
	data object Connecting : SyncState
	data object Syncing : SyncState
	data object Connected : SyncState
	data object Offline : SyncState
	data object Unauthorized : SyncState
	data object ServerReplaced : SyncState
	data object Stopped : SyncState
	data class Failed(val reason: String) : SyncState

	val needsPairing get() = this == Unauthorized || this == ServerReplaced

	/** Reconnect attempts stay offline until they succeed, so they are not re-announced. */
	fun next(report: SyncReport): SyncState = when (report.status) {
		SyncReport.Status.Connecting -> if (this == Offline) Offline else Connecting
		SyncReport.Status.Replaying -> if (this == Offline) Offline else Syncing
		SyncReport.Status.Ready -> Connected
		SyncReport.Status.Offline -> Offline
		SyncReport.Status.Unauthorized -> Unauthorized
		SyncReport.Status.StreamChanged -> ServerReplaced
		SyncReport.Status.Failed -> Failed(report.reason ?: "Unknown error")
		SyncReport.Status.Stopped -> Stopped
	}
}

/** What can be done with an entry: row actions, the row's menu and the entry screen's buttons. */
enum class EntryAction(@StringRes val label: Int) {
	Copy(R.string.action_copy),
	Rename(R.string.action_rename),
	Lock(R.string.action_lock),
	Delete(R.string.action_delete);

	companion object {
		fun available(entry: Entry) = entries.filter { it != Lock || !entry.isLocked }
	}
}

/** An action that needs something typed first. */
data class EntryPrompt(val kind: Kind, val entry: Entry) {
	enum class Kind {
		Rename,
		Lock,
		/** Copying a locked entry. */
		Copy,
	}

	val action
		get() = when (kind) {
			Kind.Rename -> EntryAction.Rename
			Kind.Lock -> EntryAction.Lock
			Kind.Copy -> EntryAction.Copy
		}
}

/** Owns the client, the saved pairing, and when sync runs. Lives as long as the process. */
class AppModel(private val app: Application) {
	val context: Context get() = app

	sealed interface Screen {
		data object Opening : Screen
		data object Setup : Screen
		data object History : Screen
		data class Failed(val message: String) : Screen
	}

	var screen by mutableStateOf<Screen>(Screen.Opening)
		private set
	var entries by mutableStateOf(emptyList<Entry>())
		private set
	var sync by mutableStateOf<SyncState>(SyncState.Connecting)
		private set
	var historyError by mutableStateOf<String?>(null)
		private set
	/** Set by a completed pairing, so the history screen moves focus to the status once. */
	var statusToFocus by mutableStateOf(false)
	var pairingAgain by mutableStateOf<SetupModel?>(null)
		private set
	/** Set when pairing again is cancelled, so its button takes focus back. */
	var pairAgainToFocus by mutableStateOf(false)
	/** Set when an error about pasting closes, so the Paste button takes focus back. */
	var pasteToFocus by mutableStateOf(false)
	/** The entry screen that is open. */
	var openEntry by mutableStateOf<String?>(null)
	var prompt by mutableStateOf<EntryPrompt?>(null)
		private set
	/** The action whose form or dialog closed over the entry screen, which still has to take focus back. */
	var closedAction by mutableStateOf<EntryAction?>(null)
	/** Waiting for the delete to be confirmed. */
	var deleting by mutableStateOf<Entry?>(null)
		private set
	var actionError by mutableStateOf<String?>(null)
		private set
	/** Where focus goes when the error closes. */
	private var errorOrigin: (() -> Unit)? = null
	/** The row the history list should give focus, once. */
	var entryToFocus by mutableStateOf<String?>(null)
	/** Waiting for the activity to ask for local network access. */
	var localNetworkRequest by mutableStateOf<CompletableDeferred<Boolean>?>(null)
		private set

	val client = AirClipClient()
	val sounds = Sounds(app)
	val scope: CoroutineScope = MainScope()

	private val announcements = MutableSharedFlow<String>(extraBufferCapacity = 8)
	/** One-time messages for the screen reader. Nothing is replayed. */
	val spoken: SharedFlow<String> = announcements.asSharedFlow()

	private val credentials = CredentialStore(app)
	private val clipboard = app.getSystemService(ClipboardManager::class.java)
	private var credential: String? = null
	private var revision: Long? = null
	/** The latest settled sync state. Passing states are skipped, so reconnecting with the same result, as on returning to the app, is not news. */
	private var outcome: SyncState? = null
	private var syncJob: Job? = null
	private var inForeground = false
	private var pending = 0
	/** What the open form did, said once it has closed. */
	private var promptResult: String? = null
	/** Text airclip itself revealed, such as a locked entry or a one-time code. Memory only. */
	private val secrets = mutableSetOf<String>()

	fun string(@StringRes id: Int, vararg arguments: Any): String = app.getString(id, *arguments)

	/** Spoken a moment late, so that closing a dialog or moving focus does not cut it off. */
	fun announce(message: String) {
		scope.launch {
			delay(150)
			announcements.emit(message)
		}
	}

	fun serverHost(): String =
		app.getSharedPreferences(SetupModel.PREFERENCES, Context.MODE_PRIVATE).getString(SetupModel.HOST_KEY, null).orEmpty()

	/** Asks for local network access if `host` needs it. False if it is needed and refused. */
	suspend fun allowLocalNetwork(host: String): Boolean {
		if (!LocalNetwork.isNeeded(app, host)) return true
		localNetworkRequest?.let { return it.await() }
		val request = CompletableDeferred<Boolean>()
		localNetworkRequest = request
		return request.await()
	}

	fun answerLocalNetwork(granted: Boolean) {
		localNetworkRequest?.complete(granted)
		localNetworkRequest = null
	}

	fun keepOut(text: String) {
		secrets += text.trim()
	}

	private fun isKeptOut(text: String) = text.trim() in secrets

	suspend fun reload() {
		try {
			entries = client.history()
		} catch (error: CoreException) {
			reportHistoryError(error)
		}
	}

	fun launch() {
		screen = Screen.Opening
		scope.launch {
			screen = try {
				val saved = withContext(Dispatchers.IO) { credentials.load() }
				if (saved == null) {
					Screen.Setup
				} else {
					open(saved)
					restartSync(running = inForeground)
					Screen.History
				}
			} catch (error: CancellationException) {
				throw error
			} catch (error: Exception) {
				Screen.Failed(error.message.orEmpty())
			}
		}
	}

	/** First setup. History is opened before the credential is saved, so an interrupted setup starts over cleanly. */
	suspend fun finishSetup(new: String) {
		open(new, fresh = true)
		withContext(Dispatchers.IO) { credentials.save(new) }
		statusToFocus = true
		screen = Screen.History
		restartSync(running = inForeground)
	}

	fun startPairingAgain() {
		val saved = credential ?: return
		pairingAgain = SetupModel(this, saved)
	}

	suspend fun finishPairingAgain(new: String) {
		val previous = credential
		restartSync(running = false)
		syncJob?.join()
		try {
			open(new, repaired = true)
			withContext(Dispatchers.IO) { credentials.save(new) }
		} catch (error: Exception) {
			if (previous != null) {
				open(previous)
				restartSync(running = inForeground)
			}
			throw error
		}
		pairingAgain = null
		statusToFocus = true
		restartSync(running = inForeground)
	}

	/** For a saved pairing that can no longer be opened. */
	fun setUpAgain() {
		screen = try {
			credentials.delete()
			Screen.Setup
		} catch (error: CredentialStore.Failure) {
			Screen.Failed(error.message.orEmpty())
		}
	}

	fun cancelPairingAgain() {
		pairingAgain = null
		pairAgainToFocus = true
	}

	fun retrySync() {
		sync = SyncState.Connecting
		restartSync(running = inForeground)
	}

	/** Sync stops in the background, as on iOS, and reconnects on return. */
	fun setForeground(foreground: Boolean) {
		if (foreground == inForeground) return
		inForeground = foreground
		if (screen != Screen.History) return
		if (foreground) {
			restartSync(running = true)
		} else {
			finishUploads()
		}
	}

	/** Gives something just pasted a few seconds to upload before sync stops. */
	private fun finishUploads() {
		scope.launch {
			for (attempt in 1..20) {
				delay(500)
				if (inForeground || pending == 0) break
			}
			if (!inForeground) {
				restartSync(running = false)
			}
		}
	}

	private suspend fun open(new: String, fresh: Boolean = false, repaired: Boolean = false) {
		client.open(historyDirectory(), new, fresh, repaired)
		credential = new
		revision = null
		sync = SyncState.Connecting
		outcome = null
		historyError = null
		entries = client.history()
	}

	private fun historyDirectory() = File(app.noBackupFilesDir, "history")

	/** Each run waits for the one before it, so a late stop cannot undo a newer start. */
	private fun restartSync(running: Boolean) {
		val previous = syncJob
		previous?.cancel()
		syncJob = scope.launch {
			previous?.join()
			if (running) {
				runSync()
			}
		}
	}

	private suspend fun runSync() {
		if (!allowLocalNetwork(serverHost())) {
			sync = SyncState.Failed(string(R.string.local_network_denied))
			return
		}
		try {
			client.start()
		} catch (error: CoreException) {
			sync = SyncState.Failed(error.message.orEmpty())
			return
		}
		try {
			while (true) {
				poll()
				delay(500)
			}
		} finally {
			withContext(NonCancellable) {
				try {
					client.stop()
				} catch (error: CoreException) {
					sync = SyncState.Failed(error.message.orEmpty())
				}
			}
		}
	}

	private suspend fun poll() {
		try {
			val report = client.poll()
			// History first, so a status change never describes rows that are not there yet.
			if (report.revision != revision) {
				entries = client.history()
				revision = report.revision
			}
			sync = sync.next(report)
			pending = report.pending
			historyError = null
			// Once per poll, so catching up does not sound once per entry.
			if (report.added) sounds.play(Sound.NewEntry)
			if (report.deleted) sounds.play(Sound.Deleted)
			if (report.paired.isNotEmpty()) {
				announce(string(R.string.device_paired, report.paired.joinToString(", ")))
			}
			val settled = sync
			if (settled != outcome && settled != SyncState.Connecting && settled != SyncState.Syncing && settled != SyncState.Stopped) {
				outcome = settled
				if (settled == SyncState.Connected) sounds.play(Sound.Connected)
				announce(statusText(settled))
			}
		} catch (error: CoreException) {
			reportHistoryError(error)
		}
	}

	private fun reportHistoryError(error: CoreException) {
		val message = string(R.string.history_unreadable, error.message.orEmpty())
		if (message != historyError) {
			announce(string(R.string.error_spoken, message))
		}
		historyError = message
	}

	fun statusText(state: SyncState = sync): String = when (state) {
		SyncState.Connecting -> string(R.string.status_connecting)
		SyncState.Syncing -> string(R.string.status_syncing)
		SyncState.Connected -> string(R.string.status_connected)
		SyncState.Offline -> string(R.string.status_offline)
		SyncState.Unauthorized -> string(R.string.status_unauthorized)
		SyncState.ServerReplaced -> string(R.string.status_replaced)
		SyncState.Stopped -> string(R.string.status_stopped)
		is SyncState.Failed -> string(R.string.status_failed, state.reason)
	}

	/** `text` is the entry's plaintext, when the caller is already showing it. */
	fun perform(action: EntryAction, entry: Entry, text: String? = null) {
		when (action) {
			EntryAction.Copy -> when {
				text != null -> copy(text, secret = entry.isLocked)
				entry.isLocked -> openPrompt(EntryPrompt(EntryPrompt.Kind.Copy, entry))
				else -> scope.launch {
					try {
						copy(client.text(entry.id, ""), secret = false)
					} catch (error: CoreException) {
						showError(string(R.string.copy_failed, error.message.orEmpty())) { returnFocus(entry, EntryAction.Copy) }
					}
				}
			}
			EntryAction.Rename -> openPrompt(EntryPrompt(EntryPrompt.Kind.Rename, entry))
			EntryAction.Lock -> openPrompt(EntryPrompt(EntryPrompt.Kind.Lock, entry))
			EntryAction.Delete -> deleting = entry
		}
	}

	private fun openPrompt(new: EntryPrompt) {
		promptResult = null
		prompt = new
	}

	/** A secret stays off other devices' clipboard tools, and `paste` will not put it back into history. */
	fun copy(text: String, secret: Boolean, message: String = string(R.string.copied)) {
		if (secret) {
			keepOut(text)
		}
		val clip = ClipData.newPlainText(string(R.string.app_name), text)
		if (secret) {
			clip.description.extras = PersistableBundle().apply {
				putBoolean(
					if (Build.VERSION.SDK_INT >= 33) ClipDescription.EXTRA_IS_SENSITIVE else "android.content.extra.IS_SENSITIVE",
					true,
				)
			}
		}
		clipboard.setPrimaryClip(clip)
		report(message)
	}

	/** An announcement made while a form is closing is lost, so it waits for `closePrompt`. */
	private fun report(message: String) {
		if (prompt == null) {
			announce(message)
		} else {
			promptResult = message
		}
	}

	/** Returns focus to where the form was opened from, then says what it did. */
	fun closePrompt() {
		val closed = prompt ?: return
		prompt = null
		returnFocus(closed.entry, closed.action)
		promptResult?.let(::announce)
		promptResult = null
	}

	/** To the entry's row, or to the action's button when the entry is open. */
	private fun returnFocus(entry: Entry, action: EntryAction) {
		if (openEntry == null) {
			entryToFocus = entry.id
		} else {
			closedAction = action
		}
	}

	fun cancelDelete() {
		val entry = deleting ?: return
		deleting = null
		returnFocus(entry, EntryAction.Delete)
	}

	private fun showError(message: String, origin: () -> Unit) {
		actionError = message
		errorOrigin = origin
	}

	fun dismissError() {
		actionError = null
		errorOrigin?.invoke()
		errorOrigin = null
	}

	fun closeEntry() {
		entryToFocus = openEntry
		openEntry = null
	}

	fun paste(text: String?) {
		if (text.isNullOrEmpty()) {
			showError(string(R.string.clipboard_empty)) { pasteToFocus = true }
			return
		}
		if (isKeptOut(text)) {
			showError(string(R.string.paste_refused)) { pasteToFocus = true }
			return
		}
		scope.launch {
			try {
				client.capture(text)
				reload()
				announce(string(if (sync == SyncState.Connected) R.string.added else R.string.added_offline))
			} catch (error: CoreException) {
				showError(error.message.orEmpty()) { pasteToFocus = true }
			}
		}
	}

	fun delete(entry: Entry) {
		deleting = null
		// Leave an open entry first, so it does not report its own deletion.
		if (openEntry == entry.id) {
			openEntry = null
		}
		// Where focus goes once the row is gone: the next older entry, or else the newer one.
		val index = entries.indexOfFirst { it.id == entry.id }
		val neighbor = entries.getOrNull(index + 1)?.id ?: entries.getOrNull(index - 1)?.id
		scope.launch {
			try {
				client.delete(entry.id)
				reload()
				entryToFocus = neighbor
				announce(string(R.string.deleted))
			} catch (error: CoreException) {
				showError(string(R.string.delete_failed, error.message.orEmpty())) { entryToFocus = entry.id }
			}
		}
	}

	suspend fun rename(entry: Entry, name: String) {
		val trimmed = name.trim()
		client.rename(entry.id, trimmed)
		reload()
		report(if (trimmed.isEmpty()) string(R.string.name_removed) else string(R.string.renamed, trimmed))
	}

	suspend fun lock(entry: Entry, password: String) {
		// The same text may still be on the clipboard.
		val text = client.text(entry.id, "")
		client.lock(entry.id, password)
		keepOut(text)
		reload()
		report(string(R.string.entry_locked))
	}
}
