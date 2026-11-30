import SwiftUI

/// The name for a rename, a new password for a lock, or the password for copying a locked entry.
struct EntryPromptView: View {
	let model: AppModel
	let prompt: EntryPrompt

	@Environment(\.dismiss) private var dismiss
	@State private var name: String
	@State private var password = ""
	@State private var confirmation = ""
	@State private var working = false
	@State private var error: String?
	@State private var failures = 0

	init(model: AppModel, prompt: EntryPrompt) {
		self.model = model
		self.prompt = prompt
		_name = State(initialValue: prompt.entry.name ?? "")
	}

	var body: some View {
		NavigationStack {
			Form {
				if let error {
					ErrorRow(message: error).id(failures)
				}
				fields
				WorkingRow(description: working ? progress : nil)
			}
			.navigationTitle(title)
			.navigationBarTitleDisplayMode(.inline)
			.toolbar {
				ToolbarItem(placement: .cancellationAction) {
					Button("Cancel") { dismiss() }
						.disabled(working)
				}
				ToolbarItem(placement: .confirmationAction) {
					Button(confirmTitle, action: confirm)
						.disabled(working)
				}
			}
		}
		.interactiveDismissDisabled(working)
	}

	@ViewBuilder private var fields: some View {
		switch prompt.kind {
		case .rename:
			Section {
				LabeledField("Name") {
					TextField("Name", text: $name)
						.submitLabel(.done)
						.onSubmit(confirm)
				}
			} footer: {
				Text("Leave it empty to remove the name. Names are not encrypted.")
			}
		case .lock:
			Section {
				LabeledField("Password") {
					SecureField("Password", text: $password)
						.textContentType(.newPassword)
				}
				LabeledField("Confirm password") {
					SecureField("Confirm password", text: $confirmation)
						.textContentType(.newPassword)
				}
			} footer: {
				Text("The text is encrypted on every device and the server. A lock cannot be removed, and a forgotten password cannot be recovered.")
			}
		case .copy:
			Section {
				LabeledField("Entry password") {
					SecureField("Entry password", text: $password)
						.submitLabel(.done)
						.onSubmit(confirm)
				}
			} footer: {
				Text("The entry stays locked.")
			}
		}
	}

	private var title: String {
		switch prompt.kind {
		case .rename: "Rename entry"
		case .lock: "Lock entry"
		case .copy: "Locked entry"
		}
	}

	private var confirmTitle: String {
		switch prompt.kind {
		case .rename: "Rename"
		case .lock: "Lock"
		case .copy: "Copy"
		}
	}

	private var progress: String {
		switch prompt.kind {
		case .rename: "Saving…"
		case .lock: "Locking…"
		case .copy: "Unlocking…"
		}
	}

	private func confirm() {
		guard !working else { return }
		Task {
			working = true
			error = nil
			defer { working = false }
			do {
				switch prompt.kind {
				case .rename:
					try await model.rename(prompt.entry, to: name)
				case .lock:
					guard password == confirmation else {
						throw CoreError(kind: .other, message: "The passwords do not match.")
					}
					try await model.lock(prompt.entry, password: password)
				case .copy:
					let text = try await model.client.text(id: prompt.entry.id, password: password)
					model.copy(text, secret: true)
				}
				dismiss()
			} catch let failure {
				error = failure.localizedDescription
				failures += 1
			}
		}
	}
}
