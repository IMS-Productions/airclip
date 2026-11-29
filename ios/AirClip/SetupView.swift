import SwiftUI

/// The server address, then pairing.
struct SetupView: View {
	@Bindable var model: SetupModel

	var body: some View {
		NavigationStack {
			Form {
				if let error = model.error, !model.showsPairing {
					ErrorRow(message: error).id(model.failures)
				}
				Section {
					LabeledField("Server host name") {
						TextField("Server host name", text: $model.host, prompt: Text("clipboard.example.com"))
							.keyboardType(.URL)
							.textContentType(.URL)
							.textInputAutocapitalization(.never)
							.autocorrectionDisabled()
							.submitLabel(.go)
							.onSubmit(connect)
					}
					LabeledField("Port") {
						TextField("Port", text: $model.port)
							.keyboardType(.numberPad)
					}
				} footer: {
					Text("The connection always uses HTTPS.")
				}
				Section {
					Button("Connect", action: connect)
						.disabled(model.working != nil)
					WorkingRow(description: model.working)
				}
			}
			.navigationTitle("Connect to AirClip")
			.navigationDestination(isPresented: $model.showsPairing) {
				PairView(model: model)
			}
			.onChange(of: model.showsPairing) {
				model.clearError()
			}
		}
	}

	private func connect() {
		Task { await model.connect() }
	}
}

/// Pairs with the checked server, during setup and when pairing again.
struct PairView: View {
	@Bindable var model: SetupModel

	var body: some View {
		Form {
			if let error = model.error {
				ErrorRow(message: error).id(model.failures)
			}
			WorkingRow(description: model.working)
			if let server = model.server {
				if server.passwordSet {
					signIn
				} else {
					newPassword
				}
				Section {
					LabeledField("One-time code") {
						TextField("One-time code", text: $model.code)
							.keyboardType(.numberPad)
							.textContentType(.oneTimeCode)
					}
					button("Pair with code", .code)
				} footer: {
					Text("Generate a code on a device that is already set up.")
				}
			} else if model.error != nil {
				Button("Try again") {
					Task { await model.connect() }
				}
			}
		}
		.navigationTitle("Pair this device")
		.navigationBarBackButtonHidden(model.working != nil)
	}

	private var signIn: some View {
		Section {
			LabeledField("Master password") {
				SecureField("Master password", text: $model.password)
					.textContentType(.password)
					.submitLabel(.go)
					.onSubmit { pair(.password) }
			}
			button("Sign in and pair", .password)
		}
	}

	private var newPassword: some View {
		Section {
			LabeledField("New master password") {
				SecureField("New master password", text: $model.password)
					.textContentType(.newPassword)
			}
			LabeledField("Confirm master password") {
				SecureField("Confirm master password", text: $model.confirmation)
					.textContentType(.newPassword)
			}
			button("Set password and pair", .newPassword)
		} footer: {
			Text("This server has no master password. It cannot be recovered.")
		}
	}

	private func button(_ title: String, _ method: PairMethod) -> some View {
		Button(title) { pair(method) }
			.disabled(model.working != nil)
	}

	private func pair(_ method: PairMethod) {
		Task { await model.pair(method) }
	}
}

/// A visible label above a field that carries the same accessibility label, so it is read once.
struct LabeledField<Field: View>: View {
	let label: String
	let field: Field

	init(_ label: String, @ViewBuilder field: () -> Field) {
		self.label = label
		self.field = field()
	}

	var body: some View {
		VStack(alignment: .leading) {
			Text(label)
				.font(.footnote)
				.accessibilityHidden(true)
			field.accessibilityLabel(label)
		}
	}
}

/// By default takes VoiceOver focus when it appears. Give it a new identity to take focus again.
struct ErrorRow: View {
	let message: String
	var takesFocus = true
	@AccessibilityFocusState private var focused: Bool

	var body: some View {
		Label(message, systemImage: "exclamationmark.triangle")
			.accessibilityElement(children: .ignore)
			.accessibilityLabel("Error: \(message)")
			.accessibilityFocused($focused)
			.task { focused = takesFocus }
	}
}

private struct WorkingRow: View {
	let description: String?

	var body: some View {
		if let description {
			ProgressView(description)
				.frame(maxWidth: .infinity)
				.task { AccessibilityNotification.Announcement(description).post() }
		}
	}
}
