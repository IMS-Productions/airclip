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
						}
						Button("Unlock", action: unlock)
							.disabled(unlocking)
						if unlocking {
							ProgressView("Unlocking…")
						}
					} else if error == nil {
						ProgressView("Opening entry…")
					}
				}
			}
		} else {
			ContentUnavailableView("This entry was deleted", systemImage: "trash")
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
		let view = UITextView()
		view.isEditable = false
		view.font = .preferredFont(forTextStyle: .body)
		view.adjustsFontForContentSizeCategory = true
		view.textContainerInset = UIEdgeInsets(top: 12, left: 12, bottom: 12, right: 12)
		view.text = text
		if takesFocus {
			// The password form was replaced; the view has to be on screen before it can take focus.
			DispatchQueue.main.async {
				UIAccessibility.post(notification: .layoutChanged, argument: view)
			}
		}
		return view
	}

	func updateUIView(_ view: UITextView, context: Context) {
		if view.text != text {
			view.text = text
		}
	}
}
