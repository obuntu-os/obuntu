import CryptoKit
import Foundation
import Security

/// Wrapper around either a Secure Enclave hardware P-256 signing key (physical iOS device)
/// or a Keychain-persisted CryptoKit P-256 signing key (simulator / macOS tests).
public enum DeviceSigningKey {
    #if os(iOS)
    case secureEnclave(SecureEnclave.P256.Signing.PrivateKey)
    #endif
    case software(P256.Signing.PrivateKey)

    public var publicKeyRaw: Data {
        switch self {
        #if os(iOS)
        case .secureEnclave(let key):
            return ObuntuCrypto.pubRaw(key.publicKey)
        #endif
        case .software(let key):
            return ObuntuCrypto.pubRaw(key.publicKey)
        }
    }

    public func sign(_ message: Data) throws -> Data {
        switch self {
        #if os(iOS)
        case .secureEnclave(let key):
            return try ObuntuCrypto.sign(secureEnclaveKey: key, message: message)
        #endif
        case .software(let key):
            return try ObuntuCrypto.sign(privateKey: key, message: message)
        }
    }
}

/// Keychain persistence for paired Obuntu hosts and non-extractable device P-256 signing keys.
public final class KeychainStore {
    public static let shared = KeychainStore()
    private let service = "dev.obuntu.companion"
    private let hostsAccount = "paired_hosts_v1"

    public init() {}

    public func loadHosts() -> [PairedHost] {
        guard let data = readGenericPassword(account: hostsAccount),
              let hosts = try? JSONDecoder().decode([PairedHost].self, from: data) else {
            return []
        }
        return hosts
    }

    public func saveHosts(_ hosts: [PairedHost]) {
        guard let data = try? JSONEncoder().encode(hosts) else { return }
        writeGenericPassword(account: hostsAccount, data: data)
    }

    public func createOrLoadSigningKey(tag: String) throws -> DeviceSigningKey {
        if let existing = readGenericPassword(account: "key_\(tag)") {
            #if os(iOS)
            if SecureEnclave.isAvailable,
               let seKey = try? SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: existing) {
                return .secureEnclave(seKey)
            }
            #endif
            if let swKey = try? P256.Signing.PrivateKey(rawRepresentation: existing) {
                return .software(swKey)
            }
        }

        #if os(iOS)
        if SecureEnclave.isAvailable,
           let seKey = try? SecureEnclave.P256.Signing.PrivateKey() {
            writeGenericPassword(account: "key_\(tag)", data: seKey.dataRepresentation)
            return .secureEnclave(seKey)
        }
        #endif

        let swKey = P256.Signing.PrivateKey()
        writeGenericPassword(account: "key_\(tag)", data: swKey.rawRepresentation)
        return .software(swKey)
    }

    public func deleteSigningKey(tag: String) {
        deleteGenericPassword(account: "key_\(tag)")
    }

    // ---- Low-level Keychain helpers

    private func writeGenericPassword(account: String, data: Data) {
        deleteGenericPassword(account: account)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            kSecValueData as String: data,
        ]
        SecItemAdd(query as CFDictionary, nil)
    }

    private func readGenericPassword(account: String) -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: AnyObject?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        return status == errSecSuccess ? (result as? Data) : nil
    }

    private func deleteGenericPassword(account: String) {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
        ]
        SecItemDelete(query as CFDictionary)
    }
}
