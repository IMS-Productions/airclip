import Foundation

/// One history row, in the order the core lists them.
struct Entry: Decodable, Identifiable, Equatable, Sendable {
	let id: String
	let name: String?
	/// Missing while the entry is locked.
	let preview: String?
	let addedAt: Date?
	let device: String?
	/// Added here and not yet echoed by the server.
	let local: Bool

	var isLocked: Bool { preview == nil }
}

/// The server to talk to: one that was typed in, or the one a saved credential belongs to.
struct Server: Encodable, Sendable {
	var host: String?
	var port: String?
	var caPem: String?
	var credential: String?
}

struct ServerInfo: Decodable, Sendable {
	let url: String
	let passwordSet: Bool
}

enum PairMethod: String, Encodable, Sendable {
	case code
	case password
	case newPassword = "new_password"
}

struct SyncReport: Decodable, Sendable {
	enum Status: String, Decodable, Sendable {
		case connecting, replaying, ready, offline, unauthorized, failed, stopped
		case streamChanged = "stream_changed"
	}

	let status: Status
	let reason: String?
	/// Changes whenever stored history does.
	let revision: UInt64
	/// Changes not yet accepted by the server.
	let pending: Int
	/// News, each reported once.
	let added: Bool
	let deleted: Bool
	let paired: [String]
}

struct PairingCode: Decodable, Sendable {
	let code: String
	let expiresIn: Int
}

struct CoreError: LocalizedError, Decodable {
	enum Kind: String, Decodable {
		case alreadySetUp = "already_set_up"
		case notSetUp = "not_set_up"
		/// The master password is needed.
		case signIn = "sign_in"
		case other
	}

	let kind: Kind
	let message: String

	var errorDescription: String? { message }
}

/// Owns the Rust client. The requests are listed in crates/airclip-ios/src/request.rs.
///
/// `@unchecked` covers the pointer: the Rust side guards its state with a mutex and asserts at
/// compile time that the client is `Send + Sync`.
final class AirClipClient: @unchecked Sendable {
	private let handle: OpaquePointer = airclip_new()

	deinit {
		airclip_free(handle)
	}

	func checkServer(_ server: Server) async throws -> ServerInfo {
		try await value(Request(op: "check_server", server: server))
	}

	/// Returns a credential, which only the core reads.
	func pair(_ server: Server, method: PairMethod, secret: String, deviceName: String) async throws -> String {
		try await value(Request(op: "pair", server: server, method: method, secret: secret, deviceName: deviceName))
	}

	func open(directory: URL, credential: String, fresh: Bool, repaired: Bool) async throws {
		try await run(Request(op: "open", directory: directory.path, credential: credential, fresh: fresh, repaired: repaired))
	}

	func start() async throws {
		try await run(Request(op: "start"))
	}

	/// Returns once the sync worker has finished.
	func stop() async throws {
		try await run(Request(op: "stop"))
	}

	func poll() async throws -> SyncReport {
		try await value(Request(op: "poll"))
	}

	func history() async throws -> [Entry] {
		try await value(Request(op: "history"))
	}

	func text(id: String, password: String) async throws -> String {
		try await value(Request(op: "text", id: id, password: password))
	}

	func capture(_ text: String) async throws {
		try await run(Request(op: "capture", text: text))
	}

	func delete(id: String) async throws {
		try await run(Request(op: "delete", id: id))
	}

	func rename(id: String, name: String) async throws {
		try await run(Request(op: "rename", id: id, name: name))
	}

	func lock(id: String, password: String) async throws {
		try await run(Request(op: "lock", id: id, password: password))
	}

	/// Without a password, uses an earlier sign-in.
	func pairingCode(password: String?, create: Bool) async throws -> PairingCode {
		try await value(Request(op: "pairing_code", password: password, create: create))
	}

	private struct Request: Encodable, Sendable {
		let op: String
		var server: Server?
		var method: PairMethod?
		var secret: String?
		var deviceName: String?
		var directory: String?
		var credential: String?
		var fresh: Bool?
		var repaired: Bool?
		var id: String?
		var password: String?
		var text: String?
		var name: String?
		var create: Bool?
	}

	private struct Failure: Decodable {
		let error: CoreError?
	}

	private struct Success<Value: Decodable>: Decodable {
		let ok: Value
	}

	private func value<Value: Decodable & Sendable>(_ request: Request) async throws -> Value {
		let reply = try await send(request)
		return try Self.decoder.decode(Success<Value>.self, from: reply).ok
	}

	private func run(_ request: Request) async throws {
		_ = try await send(request)
	}

	/// Core calls block on the network, disk or key derivation, so they run off the main actor.
	private func send(_ request: Request) async throws -> Data {
		let encoder = JSONEncoder()
		encoder.keyEncodingStrategy = .convertToSnakeCase
		let encoded = String(decoding: try encoder.encode(request), as: UTF8.self)
		let reply: Data = try await withCheckedThrowingContinuation { continuation in
			DispatchQueue.global(qos: .userInitiated).async { [self] in
				guard let pointer = airclip_call(handle, encoded) else {
					continuation.resume(throwing: CoreError(kind: .other, message: "airclip did not reply."))
					return
				}
				defer { airclip_free_string(pointer) }
				continuation.resume(returning: Data(bytes: pointer, count: strlen(pointer)))
			}
		}
		if let error = try Self.decoder.decode(Failure.self, from: reply).error {
			throw error
		}
		return reply
	}

	private static var decoder: JSONDecoder {
		let decoder = JSONDecoder()
		decoder.keyDecodingStrategy = .convertFromSnakeCase
		decoder.dateDecodingStrategy = .secondsSince1970
		return decoder
	}
}
