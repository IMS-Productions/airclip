import SwiftUI

/// Issues a one-time code for pairing another device, signing in first if that is needed.
struct PairingCodeView: View {
	let model: AppModel

	private struct Issued: Equatable {
		let code: String
		let expires: Date
	}

	private enum Step {
		case requesting, signIn, createPassword, issued, expired
	}

	@Environment(\.dismiss) private var dismiss
	@State private var step = Step.requesting
	@State private var issued: Issued?
	@State private var password = ""
	@State private var confirmation = ""
	@State private var working = false
	@State private var error: String?
	@State private var failures = 0
	@AccessibilityFocusState private var codeFocused: Bool
	@AccessibilityFocusState private var newCodeFocused: Bool

	var body: some View {
		NavigationStack {
			Form {
				if let error {
					ErrorRow(message: error).id(failures)
				}
				content
				WorkingRow(description: working ? "Generating a one-time code…" : nil)
			}
			.navigationTitle("One-time code")
			.navigationBarTitleDisplayMode(.inline)
			.toolbar {
				ToolbarItem(placement: .cancellationAction) {
					Button("Close") { dismiss() }
				}
			}
		}
		.task { await request() }
		.task(id: issued) {
			guard let issued else { return }
			codeFocused = true
			try? await Task.sleep(for: .seconds(max(0, issued.expires.timeIntervalSinceNow)))
			if !Task.isCancelled {
				step = .expired
				announce("This code has expired.")
			}
		}
	}

	@ViewBuilder private var content: some View {
		switch step {
		case .requesting:
			if error != nil {
				Button("Try again") { send() }
			}
		case .signIn:
			Section {
				LabeledField("Master password") {
					SecureField("Master password", text: $password)
						.textContentType(.password)
						.submitLabel(.go)
						.onSubmit { send() }
				}
				Button("Generate code") { send() }
					.disabled(working)
			}
		case .createPassword:
			Section {
				LabeledField("New master password") {
					SecureField("New master password", text: $password)
						.textContentType(.newPassword)
				}
				LabeledField("Confirm master password") {
					SecureField("Confirm master password", text: $confirmation)
						.textContentType(.newPassword)
				}
				Button("Set password and generate code") { send() }
					.disabled(working)
			} footer: {
				Text("This server has no master password. It cannot be recovered.")
			}
		case .issued:
			if let issued {
				Section {
					Text(issued.code)
						.font(.largeTitle.monospacedDigit())
						.textSelection(.enabled)
						// Digit by digit, not as one large number.
						.accessibilityLabel(issued.code.map(String.init).joined(separator: " "))
						.accessibilityFocused($codeFocused)
					Button("Copy code") {
						model.copy(issued.code, secret: true, saying: "Code copied.")
					}
				} header: {
					Text("One-time code")
				} footer: {
					Text("Expires at \(issued.expires.formatted(date: .omitted, time: .standard)). It can be used once.")
				}
			}
		case .expired:
			Text("This code has expired.")
			Button("Generate a new code") { send() }
				.disabled(working)
				// The code that had focus is gone.
				.accessibilityFocused($newCodeFocused)
				.task { newCodeFocused = true }
		}
	}

	private func send() {
		Task { await request() }
	}

	private func request() async {
		guard !working else { return }
		working = true
		error = nil
		defer { working = false }
		// Measured from before the request, so it is never later than the server's deadline.
		let started = Date()
		do {
			var secret: String?
			if step == .signIn || step == .createPassword {
				guard !password.isEmpty else {
					throw CoreError(kind: .other, message: "Enter the master password.")
				}
				guard step == .signIn || password == confirmation else {
					throw CoreError(kind: .other, message: "The passwords do not match.")
				}
				secret = password
			}
			let reply = try await model.client.pairingCode(password: secret, create: step == .createPassword)
			password = ""
			confirmation = ""
			model.keepOut(reply.code)
			issued = Issued(code: reply.code, expires: started.addingTimeInterval(TimeInterval(reply.expiresIn)))
			step = .issued
		} catch let failure {
			switch (failure as? CoreError)?.kind {
			case .signIn:
				step = .signIn
			case .notSetUp:
				step = .createPassword
			case .alreadySetUp:
				step = .signIn
				fail(failure)
			default:
				fail(failure)
			}
		}
	}

	private func fail(_ failure: Error) {
		error = failure.localizedDescription
		failures += 1
	}
}
