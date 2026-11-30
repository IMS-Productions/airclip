import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// What can be done with an entry: row actions, the row's menu and the entry screen's buttons.
enum EntryAction: CaseIterable {
	case copy, rename, lock, delete

	var title: String {
		switch self {
		case .copy: "Copy"
		case .rename: "Rename"
		case .lock: "Lock"
		case .delete: "Delete"
		}
	}

	var symbol: String {
		switch self {
		case .copy: "doc.on.doc"
		case .rename: "pencil"
		case .lock: "lock"
		case .delete: "trash"
		}
	}

	static func available(for entry: Entry) -> [EntryAction] {
		allCases.filter { $0 != .lock || !entry.isLocked }
	}
}

/// An action that needs something typed first.
struct EntryPrompt: Identifiable {
	enum Kind {
		case rename, lock
		/// Copying a locked entry.
		case copy
	}

	let kind: Kind
	let entry: Entry

	var id: String { "\(kind) \(entry.id)" }
}

/// Spoken a moment late and at high priority, so that closing a dialog or moving focus does not
/// cut it off.
@MainActor
func announce(_ message: String) {
	Task {
		try? await Task.sleep(for: .milliseconds(150))
		var announcement = AttributedString(message)
		announcement.accessibilitySpeechAnnouncementPriority = .high
		AccessibilityNotification.Announcement(announcement).post()
	}
}

extension AppModel {
	/// `text` is the entry's plaintext, when the caller is already showing it.
	func perform(_ action: EntryAction, on entry: Entry, text: String? = nil) {
		switch action {
		case .copy:
			if let text {
				copy(text, secret: entry.isLocked)
			} else if entry.isLocked {
				prompt = EntryPrompt(kind: .copy, entry: entry)
			} else {
				Task {
					do {
						copy(try await client.text(id: entry.id, password: ""), secret: false)
					} catch {
						actionError = "Could not copy. \(error.localizedDescription)"
					}
				}
			}
		case .rename:
			prompt = EntryPrompt(kind: .rename, entry: entry)
		case .lock:
			prompt = EntryPrompt(kind: .lock, entry: entry)
		case .delete:
			deleting = entry
		}
	}

	/// A secret stays off other devices, and `paste` will not put it back into history.
	func copy(_ text: String, secret: Bool, saying message: String = "Copied.") {
		if secret {
			keepOut(text)
		}
		UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: text]], options: secret ? [.localOnly: true] : [:])
		UINotificationFeedbackGenerator().notificationOccurred(.success)
		report(message)
	}

	/// An announcement made while a form is closing is lost, so it waits for `promptClosed`.
	private func report(_ message: String) {
		if prompt == nil {
			announce(message)
		} else {
			promptResult = message
		}
	}

	/// Returns focus to where the form was opened from, then says what it did.
	func promptClosed(overList: Bool) {
		if overList {
			entryToFocus = shownPrompt?.entry.id
		} else {
			closedPrompt = shownPrompt
		}
		if let promptResult {
			announce(promptResult)
		}
		promptResult = nil
	}

	func paste(_ text: String) async {
		guard !isKeptOut(text) else {
			actionError = "Not added. That text came from a locked entry or a one-time code."
			return
		}
		do {
			try await client.capture(text)
			await reload()
			UINotificationFeedbackGenerator().notificationOccurred(.success)
			announce(sync == .connected ? "Added to history." : "Added. It will upload when connected.")
		} catch {
			actionError = error.localizedDescription
		}
	}

	func delete(_ entry: Entry) async {
		// Where focus goes once the row is gone: the next older entry, or else the newer one.
		let index = entries.firstIndex { $0.id == entry.id }
		let neighbor = index.flatMap { index in
			entries.indices.contains(index + 1) ? entries[index + 1].id : index > 0 ? entries[index - 1].id : nil
		}
		do {
			try await client.delete(id: entry.id)
			await reload()
			entryToFocus = neighbor
			announce("Deleted.")
		} catch {
			actionError = "Could not delete. \(error.localizedDescription)"
		}
	}

	func rename(_ entry: Entry, to name: String) async throws {
		let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
		try await client.rename(id: entry.id, name: name)
		await reload()
		report(name.isEmpty ? "Name removed." : "Renamed to \(name).")
	}

	func lock(_ entry: Entry, password: String) async throws {
		// The same text may still be on the clipboard.
		let text = try await client.text(id: entry.id, password: "")
		try await client.lock(id: entry.id, password: password)
		keepOut(text)
		await reload()
		report("Entry locked.")
	}
}
