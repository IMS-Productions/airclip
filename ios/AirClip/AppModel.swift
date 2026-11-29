import Foundation
import Observation

/// Where sync stands, as the history screen reports it.
enum SyncState: Equatable {
	case connecting, syncing, connected, offline, unauthorized, serverReplaced, stopped
	case failed(String)

	var needsPairing: Bool { self == .unauthorized || self == .serverReplaced }

	/// Reconnect attempts stay "offline" until they succeed, so they are not re-announced.
	func next(_ report: SyncReport) -> SyncState {
		switch report.status {
		case .connecting: self == .offline ? .offline : .connecting
		case .replaying: self == .offline ? .offline : .syncing
		case .ready: .connected
		case .offline: .offline
		case .unauthorized: .unauthorized
		case .streamChanged: .serverReplaced
		case .failed: .failed(report.reason ?? "Unknown error")
		case .stopped: .stopped
		}
	}
}

/// Owns the client, the saved pairing, and when sync runs.
@MainActor @Observable
final class AppModel {
	enum Screen: Equatable {
		case opening
		case setup
		case history
		case failed(String)
	}

	private(set) var screen = Screen.opening
	private(set) var entries: [Entry] = []
	private(set) var sync = SyncState.connecting
	private(set) var historyError: String?
	/// Counts completed pairings, so the history screen can move focus after one.
	private(set) var pairings = 0
	var pairingAgain: SetupModel?

	let client = AirClipClient()
	private var credential: String?
	private var revision: UInt64?
	private var syncTask: Task<Void, Never>?
	private var inForeground = true

	func launch() async {
		screen = .opening
		do {
			guard let saved = try CredentialStore.load() else {
				screen = .setup
				return
			}
			try await open(saved)
			screen = .history
			restartSync(running: inForeground)
		} catch {
			screen = .failed(error.localizedDescription)
		}
	}

	/// First setup. History is opened before the credential is saved, so an interrupted setup
	/// starts over cleanly.
	func finishSetup(_ new: String) async throws {
		try await open(new, fresh: true)
		try CredentialStore.save(new)
		pairings += 1
		screen = .history
		restartSync(running: inForeground)
	}

	func startPairingAgain() {
		guard let credential else { return }
		pairingAgain = SetupModel(app: self, saved: credential)
	}

	func finishPairingAgain(_ new: String) async throws {
		let previous = credential
		restartSync(running: false)
		await syncTask?.value
		do {
			try await open(new, repaired: true)
			try CredentialStore.save(new)
		} catch {
			if let previous {
				try await open(previous)
				restartSync(running: inForeground)
			}
			throw error
		}
		pairingAgain = nil
		pairings += 1
		restartSync(running: inForeground)
	}

	/// For a saved pairing that can no longer be opened.
	func setUpAgain() {
		do {
			try CredentialStore.delete()
			screen = .setup
		} catch {
			screen = .failed(error.localizedDescription)
		}
	}

	func retrySync() {
		sync = .connecting
		restartSync(running: inForeground)
	}

	/// iOS suspends the app in the background, so sync stops there and reconnects on return.
	func setForeground(_ foreground: Bool) {
		guard foreground != inForeground else { return }
		inForeground = foreground
		if screen == .history {
			restartSync(running: foreground)
		}
	}

	private func open(_ new: String, fresh: Bool = false, repaired: Bool = false) async throws {
		var directory = URL.applicationSupportDirectory.appending(path: "AirClip", directoryHint: .isDirectory)
		try await client.open(directory: directory, credential: new, fresh: fresh, repaired: repaired)
		// Clipboard text stays out of backups, and a restore without the Keychain starts clean.
		var values = URLResourceValues()
		values.isExcludedFromBackup = true
		try directory.setResourceValues(values)
		credential = new
		revision = nil
		sync = .connecting
		historyError = nil
		entries = try await client.history()
	}

	/// Each run waits for the one before it, so a late stop cannot undo a newer start.
	private func restartSync(running: Bool) {
		let previous = syncTask
		previous?.cancel()
		syncTask = Task {
			await previous?.value
			if running && !Task.isCancelled {
				await runSync()
			}
		}
	}

	private func runSync() async {
		do {
			try await client.start()
			while !Task.isCancelled {
				await poll()
				try? await Task.sleep(for: .milliseconds(500))
			}
			try await client.stop()
		} catch {
			sync = .failed(error.localizedDescription)
		}
	}

	private func poll() async {
		do {
			let report = try await client.poll()
			// History first, so a status change never describes rows that are not there yet.
			if report.revision != revision {
				entries = try await client.history()
				revision = report.revision
			}
			sync = sync.next(report)
			historyError = nil
		} catch {
			historyError = "Could not read history. \(error.localizedDescription)"
		}
	}
}
