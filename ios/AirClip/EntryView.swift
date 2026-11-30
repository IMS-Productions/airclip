import SwiftUI
import UIKit

/// One entry in full. A locked one asks for its password, and stays locked.
struct EntryView: View {
	let model: AppModel
	let id: String

	@Environment(\.scenePhase) private var scenePhase
	@State private var text: String?
	@State private var password = ""
	@State private var unlocking = false
	@State private var error: String?
	@State private var failures = 0
	@AccessibilityFocusState private var focus: Focus?

	private enum Focus: Hashable {
		case action(EntryAction), password
	}

	private var entry: Entry? {
		model.entries.first { $0.id == id }
	}

	var body: some View {
		content
			.navigationTitle(entry?.name ?? "Entry")
			.navigationBarTitleDisplayMode(.inline)
			// Plaintext goes when the entry is deleted or becomes locked while it is open.
			.task(id: entry?.isLocked) {
				text = nil
				if entry?.isLocked == false {
					await read()
				}
			}
			.onChange(of: scenePhase) { _, phase in
				if phase == .background && entry?.isLocked == true {
					text = nil
				}
			}
			.onChange(of: model.closedPrompt?.id) {
				guard let closed = model.closedPrompt else { return }
				model.closedPrompt = nil
				let action: EntryAction = switch closed.kind {
				case .rename: .rename
				case .lock: .lock
				case .copy: .copy
				}
				// Locking removes its own button.
				let available = entry.map { EntryAction.available(for: $0).contains(action) } ?? false
				focus = available ? .action(action) : .password
			}
	}

	@ViewBuilder private var content: some View {
		if let entry {
			if let text {
				VStack(alignment: .leading, spacing: 0) {
					if let details = entry.details {
						Text(details)
							.font(.footnote)
							.foregroundStyle(.secondary)
							.padding(.horizontal)
					}
					// Above the text, so they can be reached without reading through it.
					ViewThatFits(in: .horizontal) {
						HStack { actions(entry, text: text) }
						VStack(alignment: .leading) { actions(entry, text: text) }
					}
					.buttonStyle(.bordered)
					.padding([.horizontal, .top])
					TextViewer(text: text, takesFocus: entry.isLocked)
				}
			} else {
				Form {
					if let error {
						ErrorRow(message: error).id(failures)
					}
					if entry.isLocked {
						if let details = entry.details {
							Text(details)
						}
						LabeledField("Entry password") {
							SecureField("Entry password", text: $password)
								.submitLabel(.go)
								.onSubmit(unlock)
								.accessibilityFocused($focus, equals: .password)
						}
						Button("Unlock", action: unlock)
							.disabled(unlocking)
						WorkingRow(description: unlocking ? "Unlocking…" : nil)
						Section {
							actions(entry, text: nil)
						}
					} else if error == nil {
						ProgressView("Opening entry…")
					}
				}
			}
		} else {
			ContentUnavailableView("This entry was deleted", systemImage: "trash")
				// It replaces whatever was being read, which VoiceOver does not say by itself.
				.task { AccessibilityNotification.Announcement("This entry was deleted").post() }
		}
	}

	private func actions(_ entry: Entry, text: String?) -> some View {
		ForEach(EntryAction.available(for: entry), id: \.self) { action in
			Button(action.title, role: action == .delete ? .destructive : nil) {
				model.perform(action, on: entry, text: text)
			}
			.accessibilityFocused($focus, equals: .action(action))
		}
	}

	private func unlock() {
		guard !unlocking else { return }
		Task {
			unlocking = true
			await read()
			unlocking = false
		}
	}

	private func read() async {
		error = nil
		do {
			text = try await model.client.text(id: id, password: password)
			password = ""
		} catch let failure {
			error = failure.localizedDescription
			failures += 1
		}
	}
}

/// A read-only text view: it stays quick with large entries, and VoiceOver can read it by
/// character, word or line.
private struct TextViewer: UIViewRepresentable {
	let text: String
	let takesFocus: Bool

	func makeUIView(context: Context) -> UITextView {
		let view = FocusingTextView()
		view.takesFocus = takesFocus
		view.isEditable = false
		view.font = .preferredFont(forTextStyle: .body)
		view.adjustsFontForContentSizeCategory = true
		view.textContainerInset = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
		view.text = text
		return view
	}

	func updateUIView(_ view: UITextView, context: Context) {
		if view.text != text {
			view.text = text
		}
	}
}

/// Takes VoiceOver focus once it is on screen, for when it replaces the password form.
private final class FocusingTextView: UITextView {
	var takesFocus = false

	override func didMoveToWindow() {
		super.didMoveToWindow()
		if takesFocus && window != nil {
			takesFocus = false
			UIAccessibility.post(notification: .layoutChanged, argument: self)
		}
	}
}
