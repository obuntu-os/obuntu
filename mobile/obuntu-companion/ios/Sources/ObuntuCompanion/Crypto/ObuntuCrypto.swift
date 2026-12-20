import CryptoKit
import Foundation
import Security

/// Cryptographic primitives matching overlay/usr/local/lib/obuntu/companion/core.py
/// and overlay/usr/share/obuntu/phone/crypto.js byte-for-byte.
///
/// - Device signing key: P-256 in Secure Enclave (hardware-backed, non-extractable) with Keychain fallback.
/// - Signatures: raw 64-byte IEEE P1363 (r || s) via CryptoKit `rawRepresentation`.
/// - Password encryption: ephemeral ECDH P-256 + HKDF-SHA256 + AES-256-GCM with AAD, and (iOS 26 and later, when the
///   computer offers it) the post-quantum hybrid ML-KEM-768 (CryptoKit) + P-256, see PROTOCOL.md section 5a.
public enum ObuntuCrypto {
    public static let pwInfoPrefix = "obuntu-phone/pw/v1|"
    public static let pwInfoPrefixPQ = "obuntu-phone/pw/v2-mlkem768-p256|"
    public static let pqTag: UInt8 = 0x02
    public static let mlkem768PubLen = 1184
    public static let mlkem768CtLen = 1088

    public enum CryptoError: Error, LocalizedError {
        case invalidPublicKey
        case invalidSignature
        case invalidBlob
        case encodingFailed

        public var errorDescription: String? {
            switch self {
            case .invalidPublicKey: return "Invalid P-256 public key"
            case .invalidSignature: return "Invalid ECDSA signature"
            case .invalidBlob: return "Invalid encrypted password payload"
            case .encodingFailed: return "UTF-8 encoding failed"
            }
        }
    }

    // ---- Base64url (no padding) & Hex

    public static func b64u(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    public static func unb64u(_ text: String) -> Data? {
        var s = text.trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let rem = s.count % 4
        if rem != 0 {
            s += String(repeating: "=", count: 4 - rem)
        }
        return Data(base64Encoded: s)
    }

    public static func sha256(_ data: Data) -> Data {
        Data(SHA256.hash(data: data))
    }

    public static func hexLower(_ data: Data) -> String {
        data.map { String(format: "%02x", $0) }.joined()
    }

    public static func nonce() -> String {
        var bytes = Data(count: 16)
        _ = bytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 16, $0.baseAddress!) }
        return b64u(bytes)
    }

    /// 128-bit identity fingerprint carried in the pairing QR (`k`).
    public static func fingerprint(identityPubRaw: Data) -> String {
        b64u(sha256(identityPubRaw).prefix(16))
    }

    // ---- X9.62 uncompressed 65-byte P-256 public keys

    public static func pubRaw(_ key: P256.Signing.PublicKey) -> Data {
        Data([0x04]) + key.rawRepresentation
    }

    public static func pubRaw(_ key: P256.KeyAgreement.PublicKey) -> Data {
        Data([0x04]) + key.rawRepresentation
    }

    public static func signingPubFromRaw(_ raw: Data) throws -> P256.Signing.PublicKey {
        guard raw.count == 65, raw.first == 0x04 else { throw CryptoError.invalidPublicKey }
        return try P256.Signing.PublicKey(x963Representation: raw)
    }

    public static func agreementPubFromRaw(_ raw: Data) throws -> P256.KeyAgreement.PublicKey {
        guard raw.count == 65, raw.first == 0x04 else { throw CryptoError.invalidPublicKey }
        return try P256.KeyAgreement.PublicKey(x963Representation: raw)
    }

    // ---- Canonical protocol messages

    public static func requestMessage(
        method: String,
        path: String,
        ts: String,
        nonce: String,
        body: Data,
        session: String
    ) -> Data {
        let joined = ["req", method, path, ts, nonce, hexLower(sha256(body)), session].joined(separator: "\n")
        return Data(joined.utf8)
    }

    public static func responseMessage(nonce: String, status: Int, body: Data) -> Data {
        let joined = ["resp", nonce, String(status), hexLower(sha256(body))].joined(separator: "\n")
        return Data(joined.utf8)
    }

    public static func pairMessage(token: String, name: String, nonce: String) -> Data {
        Data(["pair", token, name, nonce].joined(separator: "\n").utf8)
    }

    public static func encMessage(_ encPubRaw: Data) -> Data {
        Data("enc\n".utf8) + encPubRaw
    }

    /// What the computer's identity key signs so the phone trusts its ML-KEM-768 key.
    public static func kemMessage(_ kemPubRaw: Data) -> Data {
        Data("kem\n".utf8) + kemPubRaw
    }

    public static func pairBind(token: String, nonce: String) -> String {
        "pair|\(token)|\(nonce)"
    }

    public static func bindId(_ parts: String...) -> String {
        var hasher = SHA256()
        for part in parts {
            let bytes = Data(part.utf8)
            var lenBE = UInt32(bytes.count).bigEndian
            withUnsafeBytes(of: &lenBE) { hasher.update(bufferPointer: $0) }
            hasher.update(data: bytes)
        }
        return b64u(Data(hasher.finalize()).prefix(18))
    }

    // ---- ECDSA P-256 (raw 64-byte r || s)

    public static func sign(privateKey: P256.Signing.PrivateKey, message: Data) throws -> Data {
        let sig = try privateKey.signature(for: message)
        return sig.rawRepresentation
    }

    #if os(iOS)
    public static func sign(secureEnclaveKey: SecureEnclave.P256.Signing.PrivateKey, message: Data) throws -> Data {
        let sig = try secureEnclaveKey.signature(for: message)
        return sig.rawRepresentation
    }
    #endif

    public static func verify(pubRaw: Data, message: Data, rawSig64: Data) -> Bool {
        guard pubRaw.count == 65, rawSig64.count == 64 else { return false }
        guard let key = try? signingPubFromRaw(pubRaw),
              let sig = try? P256.Signing.ECDSASignature(rawRepresentation: rawSig64) else {
            return false
        }
        return key.isValidSignature(sig, for: message)
    }

    // ---- End-to-end password encryption: ECDH P-256 + HKDF-SHA256 + AES-256-GCM

    public static func derivePasswordKey(sharedSecret: SharedSecret, aad: String) -> SymmetricKey {
        let info = Data((pwInfoPrefix + aad).utf8)
        return sharedSecret.hkdfDerivedSymmetricKey(
            using: SHA256.self,
            salt: Data(),
            sharedInfo: info,
            outputByteCount: 32
        )
    }

    /// Encrypts a password end-to-end for the computer's `encPubRaw` key bound to `aad`.
    /// Zeroes mutable plaintext bytes immediately after sealing.
    /// Output wire format: eph_pub_raw(65) || iv(12) || ciphertext || gcm_tag(16).
    public static func encryptPassword(encPubRaw: Data, password: String, aad: String) throws -> Data {
        var plain = Data(password.utf8)
        defer {
            if !plain.isEmpty {
                plain.resetBytes(in: 0..<plain.count)
            }
        }
        let eph = P256.KeyAgreement.PrivateKey()
        let nonce = AES.GCM.Nonce()
        return try encryptPasswordWithParams(
            encPubRaw: encPubRaw,
            plaintext: plain,
            aad: aad,
            ephemeralKey: eph,
            nonce: nonce
        )
    }

    /// Deterministic encryption helper used by `encryptPassword` and test-vector validation.
    public static func encryptPasswordWithParams(
        encPubRaw: Data,
        plaintext: Data,
        aad: String,
        ephemeralKey: P256.KeyAgreement.PrivateKey,
        nonce: AES.GCM.Nonce
    ) throws -> Data {
        let srvKey = try agreementPubFromRaw(encPubRaw)
        let shared = try ephemeralKey.sharedSecretFromKeyAgreement(with: srvKey)
        let aesKey = derivePasswordKey(sharedSecret: shared, aad: aad)
        let sealed = try AES.GCM.seal(plaintext, using: aesKey, nonce: nonce, authenticating: Data(aad.utf8))
        return pubRaw(ephemeralKey.publicKey) + Data(nonce) + sealed.ciphertext + sealed.tag
    }

    /// Decrypts a wire password blob (used by XCTest to verify test-vectors.json round-trips).
    public static func decryptPassword(encPrivateKey: P256.KeyAgreement.PrivateKey, blob: Data, aad: String) -> Data? {
        guard blob.count >= 65 + 12 + 16 + 1 else { return nil }
        let ephPubRaw = blob.prefix(65)
        let ivData = blob.dropFirst(65).prefix(12)
        let ctAndTag = blob.dropFirst(77)
        let ct = ctAndTag.dropLast(16)
        let tag = ctAndTag.suffix(16)
        guard let ephPub = try? agreementPubFromRaw(Data(ephPubRaw)),
              let shared = try? encPrivateKey.sharedSecretFromKeyAgreement(with: ephPub),
              let nonce = try? AES.GCM.Nonce(data: ivData),
              let box = try? AES.GCM.SealedBox(nonce: nonce, ciphertext: ct, tag: tag) else {
            return nil
        }
        let aesKey = derivePasswordKey(sharedSecret: shared, aad: aad)
        return try? AES.GCM.open(box, using: aesKey, authenticating: Data(aad.utf8))
    }

    // ---- Post-quantum hybrid: ML-KEM-768 + P-256 (PROTOCOL.md section 5a)

    /// HKDF-SHA256(ikm = ecdh_shared || mlkem_shared, salt = SHA-256(eph_pub || mlkem_ct), info = v2 prefix + aad).
    public static func derivePasswordKeyPQ(ecdhShared: Data, kemShared: Data, ephPubRaw: Data, kemCt: Data, aad: String) -> SymmetricKey {
        var ikm = ecdhShared + kemShared
        defer { ikm.resetBytes(in: 0..<ikm.count) }
        return HKDF<SHA256>.deriveKey(
            inputKeyMaterial: SymmetricKey(data: ikm),
            salt: sha256(ephPubRaw + kemCt),
            info: Data((pwInfoPrefixPQ + aad).utf8),
            outputByteCount: 32
        )
    }

    /// The deterministic half of the hybrid (ML-KEM already done): blob = 0x02 || eph_pub(65) || mlkem_ct(1088) || iv(12) || AES-GCM.
    /// Works on every iOS version; the test vectors use it.
    public static func encryptPasswordPQWithParams(
        encPubRaw: Data,
        kemCt: Data,
        kemShared: Data,
        plaintext: Data,
        aad: String,
        ephemeralKey: P256.KeyAgreement.PrivateKey,
        nonce: AES.GCM.Nonce
    ) throws -> Data {
        guard kemCt.count == mlkem768CtLen else { throw CryptoError.invalidBlob }
        let srvKey = try agreementPubFromRaw(encPubRaw)
        let shared = try ephemeralKey.sharedSecretFromKeyAgreement(with: srvKey)
        var ecdh = shared.withUnsafeBytes { Data($0) }
        defer { ecdh.resetBytes(in: 0..<ecdh.count) }
        let ephPub = pubRaw(ephemeralKey.publicKey)
        let aesKey = derivePasswordKeyPQ(ecdhShared: ecdh, kemShared: kemShared, ephPubRaw: ephPub, kemCt: kemCt, aad: aad)
        let sealed = try AES.GCM.seal(plaintext, using: aesKey, nonce: nonce, authenticating: Data(aad.utf8))
        return Data([pqTag]) + ephPub + kemCt + Data(nonce) + sealed.ciphertext + sealed.tag
    }

    /// True when this iPhone can make the post-quantum hybrid (CryptoKit ML-KEM-768: iOS 26 / macOS 26 and the SDK that has it).
    public static var postQuantumAvailable: Bool {
        #if compiler(>=6.2)
        if #available(iOS 26.0, macOS 26.0, *) { return true }
        #endif
        return false
    }

    /// ML-KEM-768 encapsulation to the computer's key: (ciphertext 1088 bytes, shared secret 32 bytes); nil when unavailable.
    public static func mlkemEncapsulate(kemPubRaw: Data) throws -> (ct: Data, shared: Data)? {
        #if compiler(>=6.2)
        if #available(iOS 26.0, macOS 26.0, *) {
            guard kemPubRaw.count == mlkem768PubLen else { throw CryptoError.invalidPublicKey }
            let pub = try MLKEM768.PublicKey(rawRepresentation: kemPubRaw)
            let result = try pub.encapsulate()
            return (result.encapsulated, result.sharedSecret.withUnsafeBytes { Data($0) })
        }
        #endif
        return nil
    }

    /// Decapsulation from the 64-byte seed (XCTest only: the phone never holds an ML-KEM private key).
    public static func mlkemDecapsulate(seed: Data, publicKey: Data, ct: Data) throws -> Data? {
        #if compiler(>=6.2)
        if #available(iOS 26.0, macOS 26.0, *) {
            let priv = try MLKEM768.PrivateKey(seedRepresentation: seed, publicKey: try MLKEM768.PublicKey(rawRepresentation: publicKey))
            return try priv.decapsulate(ct).withUnsafeBytes { Data($0) }
        }
        #endif
        return nil
    }

    /// The hybrid when the computer published a (signature-checked) ML-KEM key and this iPhone can do ML-KEM;
    /// otherwise the phase-1 scheme. `quantumSafe` in the result says which one was used.
    public static func encryptPasswordFor(encPubRaw: Data, kemPubRaw: Data?, password: String, aad: String) throws -> (blob: Data, quantumSafe: Bool) {
        if let kem = kemPubRaw, kem.count == mlkem768PubLen, var enc = try mlkemEncapsulate(kemPubRaw: kem) {
            var plain = Data(password.utf8)
            defer {
                if !plain.isEmpty { plain.resetBytes(in: 0..<plain.count) }
                enc.shared.resetBytes(in: 0..<enc.shared.count)
            }
            let blob = try encryptPasswordPQWithParams(encPubRaw: encPubRaw, kemCt: enc.ct, kemShared: enc.shared, plaintext: plain,
                                                       aad: aad, ephemeralKey: P256.KeyAgreement.PrivateKey(), nonce: AES.GCM.Nonce())
            return (blob, true)
        }
        return (try encryptPassword(encPubRaw: encPubRaw, password: password, aad: aad), false)
    }
}
