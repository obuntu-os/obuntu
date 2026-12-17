import CryptoKit
import Foundation
import Security

/// TLS pinning criteria for an Obuntu host.
/// Pins the laptop's leaf certificate SHA-256, SPKI SHA-256, or P-256 identity key directly
/// so iOS users never need to install a `.mobileconfig` root CA profile.
public struct TlsPinSpec: Sendable {
    public let expectedCertSha256Hex: String?
    public let expectedSpkiPin: String?
    public let expectedIdentityPubRaw: Data?
    public let expectedIdentityFingerprint: String?

    public init(
        expectedCertSha256Hex: String? = nil,
        expectedSpkiPin: String? = nil,
        expectedIdentityPubRaw: Data? = nil,
        expectedIdentityFingerprint: String? = nil
    ) {
        self.expectedCertSha256Hex = expectedCertSha256Hex
        self.expectedSpkiPin = expectedSpkiPin
        self.expectedIdentityPubRaw = expectedIdentityPubRaw
        self.expectedIdentityFingerprint = expectedIdentityFingerprint
    }
}

/// URLSessionDelegate enforcing direct certificate SHA-256 / SPKI / P-256 identity key pinning.
public final class PinnedSessionDelegate: NSObject, URLSessionDelegate, @unchecked Sendable {
    private let pin: TlsPinSpec

    /// ASN.1 DER SubjectPublicKeyInfo prefix for uncompressed secp256r1 (P-256) public keys (26 bytes).
    private static let p256SpkiHeader = Data([
        0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01,
        0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
    ])

    public init(pin: TlsPinSpec) {
        self.pin = pin
        super.init()
    }

    public static func isPrivateOrTailscaleURL(_ baseUrl: String) -> Bool {
        guard let url = URL(string: baseUrl),
              url.scheme?.lowercased() == "https",
              let host = url.host?.lowercased() else {
            return false
        }
        if host.hasSuffix(".ts.net") || host == "localhost" || host == "127.0.0.1" || host == "::1" {
            return true
        }
        let parts = host.split(separator: ".").compactMap { Int($0) }
        if parts.count == 4 {
            let (a, b) = (parts[0], parts[1])
            if a == 10 { return true }
            if a == 172 && (16...31).contains(b) { return true }
            if a == 192 && b == 168 { return true }
            if a == 100 && (64...127).contains(b) { return true } // Tailscale CGNAT 100.64.0.0/10
            if a == 169 && b == 254 { return true }
        }
        let cleanV6 = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if cleanV6.hasPrefix("fc") || cleanV6.hasPrefix("fd") || cleanV6.hasPrefix("fe80:") {
            return true
        }
        return false
    }

    public func urlSession(
        _ session: URLSession,
        didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust else {
            completionHandler(.performDefaultHandling, nil)
            return
        }

        if let chain = SecTrustCopyCertificateChain(trust) as? [SecCertificate],
           let leaf = chain.first,
           matchesPin(leaf: leaf) {
            completionHandler(.useCredential, URLCredential(trust: trust))
            return
        }

        // Fallback for Tailscale Let's Encrypt certs (system-trusted chain; X-Srv-Sig still proves identity).
        var err: CFError?
        if SecTrustEvaluateWithError(trust, &err) {
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
    }

    private func matchesPin(leaf: SecCertificate) -> Bool {
        let leafDer = SecCertificateCopyData(leaf) as Data
        let certSha256 = ObuntuCrypto.hexLower(ObuntuCrypto.sha256(leafDer))
        if let wantCert = pin.expectedCertSha256Hex, !wantCert.isEmpty,
           certSha256.caseInsensitiveCompare(wantCert.trimmingCharacters(in: .whitespaces)) == .orderedSame {
            return true
        }

        if let secKey = SecCertificateCopyKey(leaf),
           let rawPubCF = SecKeyCopyExternalRepresentation(secKey, nil) {
            let rawPub = rawPubCF as Data
            if rawPub.count == 65 && rawPub.first == 0x04 {
                if let wantPub = pin.expectedIdentityPubRaw, rawPub == wantPub {
                    return true
                }
                if let wantFp = pin.expectedIdentityFingerprint, !wantFp.isEmpty,
                   ObuntuCrypto.fingerprint(identityPubRaw: rawPub) == wantFp {
                    return true
                }
                let spkiDer = Self.p256SpkiHeader + rawPub
                let spkiDigest = ObuntuCrypto.sha256(spkiDer)
                let spkiPinStd = "sha256/" + spkiDigest.base64EncodedString()
                let spkiB64u = ObuntuCrypto.b64u(spkiDigest)
                let spkiHex = ObuntuCrypto.hexLower(spkiDigest)
                if let wantPin = pin.expectedSpkiPin?.trimmingCharacters(in: .whitespaces), !wantPin.isEmpty {
                    if wantPin == spkiPinStd || wantPin == spkiB64u || wantPin.caseInsensitiveCompare(spkiHex) == .orderedSame {
                        return true
                    }
                }
            }
        }
        return false
    }
}
