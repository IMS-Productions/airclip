import Observation
import UIKit

/// The state of setup, and of pairing again with the saved server.
@MainActor @Observable
final class SetupModel {
	private static let hostKey = "serverHost"
	private static let portKey = "serverPort"

	var host = UserDefaults.standard.string(forKey: hostKey) ?? ""
	var port = UserDefaults.standard.string(forKey: portKey) ?? "443"
	var password = ""
	var confirmation = ""
	var code = ""
	var showsPairing = false

	private(set) var server: ServerInfo?
	private(set) var working: String?
	private(set) var error: String?
	/// Counts failures, so a repeated message still takes focus.
	private(set) var failures = 0

	private let app: AppModel
	private let saved: String?
	private var checked: Server?

	var isPairingAgain: Bool { saved != nil }

	init(app: AppModel, saved: String? = nil) {
		self.app = app
		self.saved = saved
	}

	func clearError() {
		error = nil
	}

	func connect() async {
		await perform("Connecting to the server…") {
			var target = Server(credential: saved)
			if saved == nil {
				guard !host.trimmingCharacters(in: .whitespaces).isEmpty else {
					throw CoreError(kind: .other, message: "Enter the server host name.")
				}
				target = Server(host: host, port: port, caPem: try Self.privateCA())
			}
			server = try await app.client.checkServer(target)
			checked = target
			if saved == nil {
				UserDefaults.standard.set(host, forKey: Self.hostKey)
				UserDefaults.standard.set(port, forKey: Self.portKey)
				showsPairing = true
			}
		}
	}

	func pair(_ method: PairMethod) async {
		guard let checked else { return }
		await perform("Pairing this device…") {
			let secret = try secret(for: method)
			let credential = try await app.client.pair(checked, method: method, secret: secret, deviceName: UIDevice.current.name)
			if method == .code {
				Sound.paired.play()
			}
			if isPairingAgain {
				try await app.finishPairingAgain(credential)
			} else {
				try await app.finishSetup(credential)
			}
		}
	}

	private func secret(for method: PairMethod) throws -> String {
		func require(_ value: String, _ message: String) throws -> String {
			guard !value.isEmpty else { throw CoreError(kind: .other, message: message) }
			return value
		}
		switch method {
		case .code:
			return try require(code.trimmingCharacters(in: .whitespaces), "Enter the one-time code.")
		case .password:
			return try require(password, "Enter the master password.")
		case .newPassword:
			guard password == confirmation else {
				throw CoreError(kind: .other, message: "The passwords do not match.")
			}
			return try require(password, "Enter a master password.")
		}
	}

	private func perform(_ description: String, _ action: () async throws -> Void) async {
		guard working == nil else { return }
		working = description
		error = nil
		defer { working = nil }
		do {
			try await action()
		} catch let failure {
			// The server was set up, or reset, since it was checked.
			if let kind = (failure as? CoreError)?.kind, let info = server, kind != .other {
				server = ServerInfo(url: info.url, passwordSet: kind == .alreadySetUp)
				password = ""
				confirmation = ""
			}
			error = failure.localizedDescription
			failures += 1
		}
	}

	/// Debug builds can trust a private CA for a test server, as the desktop client does.
	private static func privateCA() throws -> String? {
		#if DEBUG
		if let path = ProcessInfo.processInfo.environment["AIRCLIP_CA_FILE"] {
			return try String(contentsOfFile: path, encoding: .utf8)
		}
		#endif
		return nil
	}
}
