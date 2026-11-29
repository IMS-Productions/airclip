import Foundation
import Security

/// The pairing credential, kept as one Keychain item that never leaves this device.
enum CredentialStore {
	struct Failure: LocalizedError {
		let status: OSStatus

		var errorDescription: String? {
			let reason = SecCopyErrorMessageString(status, nil) as String? ?? "error \(status)"
			return "The Keychain could not be used: \(reason)"
		}
	}

	private static var item: [CFString: Any] {
		[
			kSecClass: kSecClassGenericPassword,
			kSecAttrService: "com.ims-productions.airclip",
			kSecAttrAccount: "pairing",
		]
	}

	/// Returns nil only when nothing is saved, so an unreadable Keychain is not taken for a new device.
	static func load() throws -> String? {
		var query = item
		query[kSecReturnData] = true
		var result: CFTypeRef?
		let status = SecItemCopyMatching(query as CFDictionary, &result)
		if status == errSecItemNotFound {
			return nil
		}
		guard status == errSecSuccess, let data = result as? Data else {
			throw Failure(status: status)
		}
		return String(decoding: data, as: UTF8.self)
	}

	static func save(_ credential: String) throws {
		let values: [CFString: Any] = [
			kSecValueData: Data(credential.utf8),
			kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
		]
		var status = SecItemUpdate(item as CFDictionary, values as CFDictionary)
		if status == errSecItemNotFound {
			status = SecItemAdd(item.merging(values) { _, new in new } as CFDictionary, nil)
		}
		guard status == errSecSuccess else {
			throw Failure(status: status)
		}
	}

	static func delete() throws {
		let status = SecItemDelete(item as CFDictionary)
		guard status == errSecSuccess || status == errSecItemNotFound else {
			throw Failure(status: status)
		}
	}
}
