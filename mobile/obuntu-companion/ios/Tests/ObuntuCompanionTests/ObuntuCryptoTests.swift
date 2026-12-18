import CryptoKit
import Foundation
import XCTest
#if canImport(ObuntuCompanionCore)
@testable import ObuntuCompanionCore
#else
@testable import ObuntuCompanion
#endif

final class ObuntuCryptoTests: XCTestCase {
    private func loadVectors() throws -> [String: Any] {
        let base = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // ObuntuCompanionTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // ios
            .deletingLastPathComponent() // obuntu-companion
            .appendingPathComponent("test-vectors.json")
        let data = try Data(contentsOf: base)
        return try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func hexToData(_ hex: String) -> Data {
        var data = Data(capacity: hex.count / 2)
        var idx = hex.startIndex
        while idx < hex.endIndex {
            let next = hex.index(idx, offsetBy: 2)
            if let byte = UInt8(hex[idx..<next], radix: 16) {
                data.append(byte)
            }
            idx = next
        }
        return data
    }

    func testDeterministicVectorsMatchCorePy() throws {
        let v = try loadVectors()
        let keys = try XCTUnwrap(v["keys"] as? [String: Any])
        let idKey = try XCTUnwrap(keys["identity"] as? [String: Any])
        let encKey = try XCTUnwrap(keys["enc"] as? [String: Any])
        let devKey = try XCTUnwrap(keys["device"] as? [String: Any])

        let idPub = try XCTUnwrap(ObuntuCrypto.unb64u(idKey["public_raw_b64u"] as! String))
        let encPub = try XCTUnwrap(ObuntuCrypto.unb64u(encKey["public_raw_b64u"] as! String))
        let devPub = try XCTUnwrap(ObuntuCrypto.unb64u(devKey["public_raw_b64u"] as! String))

        XCTAssertEqual(ObuntuCrypto.fingerprint(identityPubRaw: idPub), idKey["fingerprint"] as? String)
        XCTAssertTrue(ObuntuCrypto.verify(
            pubRaw: idPub,
            message: ObuntuCrypto.encMessage(encPub),
            rawSig64: try XCTUnwrap(ObuntuCrypto.unb64u(encKey["enc_sig_b64u"] as! String))
        ))

        let sr = try XCTUnwrap(v["signed_request_response"] as? [String: Any])
        let reqMsg = ObuntuCrypto.requestMessage(
            method: sr["method"] as! String,
            path: sr["path"] as! String,
            ts: sr["ts"] as! String,
            nonce: sr["nonce"] as! String,
            body: Data((sr["body_utf8"] as! String).utf8),
            session: sr["session"] as! String
        )
        XCTAssertEqual(String(data: reqMsg, encoding: .utf8), sr["request_message_utf8"] as? String)
        XCTAssertTrue(ObuntuCrypto.verify(
            pubRaw: devPub,
            message: reqMsg,
            rawSig64: try XCTUnwrap(ObuntuCrypto.unb64u(sr["request_sig_b64u"] as! String))
        ))

        let sys = try XCTUnwrap(v["system_auth_password"] as? [String: Any])
        let bindId = ObuntuCrypto.bindId(
            sys["card_nonce"] as! String,
            sys["action_id"] as! String,
            sys["polkit_cookie"] as! String
        )
        XCTAssertEqual(bindId, sys["bind_id"] as? String)

        let encPriv = try P256.KeyAgreement.PrivateKey(rawRepresentation: hexToData(encKey["private_scalar_hex"] as! String))
        let ephPriv = try P256.KeyAgreement.PrivateKey(rawRepresentation: hexToData(sys["ephemeral_private_scalar_hex"] as! String))
        let nonce = try AES.GCM.Nonce(data: hexToData(sys["iv_hex"] as! String))
        let blob = try ObuntuCrypto.encryptPasswordWithParams(
            encPubRaw: encPub,
            plaintext: Data((sys["password_utf8"] as! String).utf8),
            aad: bindId,
            ephemeralKey: ephPriv,
            nonce: nonce
        )
        XCTAssertEqual(ObuntuCrypto.b64u(blob), sys["ct_b64u"] as? String)

        let opened = ObuntuCrypto.decryptPassword(encPrivateKey: encPriv, blob: blob, aad: bindId)
        XCTAssertEqual(opened, Data((sys["password_utf8"] as! String).utf8))
        XCTAssertNil(ObuntuCrypto.decryptPassword(encPrivateKey: encPriv, blob: blob, aad: bindId + "x"))
    }

    func testQrParsingBothFormats() throws {
        let v = try loadVectors()
        let qrs = try XCTUnwrap(v["qr_uris"] as? [String: Any])
        let exp = try XCTUnwrap(qrs["expected"] as? [String: Any])

        let pwa = try XCTUnwrap(QrPairingPayload.parse(qrs["https_pwa"] as! String))
        XCTAssertEqual(pwa.baseUrl, exp["base_url"] as? String)
        XCTAssertEqual(pwa.token, exp["token"] as? String)
        XCTAssertEqual(pwa.identityFingerprint, exp["k"] as? String)

        let nativeQr = try XCTUnwrap(QrPairingPayload.parse(qrs["obp1_native"] as! String))
        XCTAssertEqual(nativeQr.baseUrl, exp["base_url"] as? String)
        XCTAssertEqual(nativeQr.token, exp["token"] as? String)
        XCTAssertEqual(nativeQr.identityFingerprint, exp["k"] as? String)
        XCTAssertEqual(nativeQr.spkiPinB64u, exp["pin_b64u"] as? String)
    }

    func testPairingPasswordAndSseFrames() throws {
        let v = try loadVectors()
        let keys = try XCTUnwrap(v["keys"] as? [String: Any])
        let idKey = try XCTUnwrap(keys["identity"] as? [String: Any])
        let encKey = try XCTUnwrap(keys["enc"] as? [String: Any])
        let idPub = try XCTUnwrap(ObuntuCrypto.unb64u(idKey["public_raw_b64u"] as! String))
        let encPub = try XCTUnwrap(ObuntuCrypto.unb64u(encKey["public_raw_b64u"] as! String))
        let encPriv = try P256.KeyAgreement.PrivateKey(rawRepresentation: hexToData(encKey["private_scalar_hex"] as! String))

        let pair = try XCTUnwrap(v["pairing"] as? [String: Any])
        let pairBind = ObuntuCrypto.pairBind(token: pair["token"] as! String, nonce: pair["nonce"] as! String)
        XCTAssertEqual(pairBind, pair["pair_bind"] as? String)
        let ephPriv = try P256.KeyAgreement.PrivateKey(rawRepresentation: hexToData(pair["ephemeral_private_scalar_hex"] as! String))
        let nonce = try AES.GCM.Nonce(data: hexToData(pair["iv_hex"] as! String))
        let blob = try ObuntuCrypto.encryptPasswordWithParams(
            encPubRaw: encPub,
            plaintext: Data((pair["password_utf8"] as! String).utf8),
            aad: pairBind,
            ephemeralKey: ephPriv,
            nonce: nonce
        )
        XCTAssertEqual(ObuntuCrypto.b64u(blob), pair["pw_blob_b64u"] as? String)
        XCTAssertEqual(
            ObuntuCrypto.decryptPassword(encPrivateKey: encPriv, blob: blob, aad: pairBind),
            Data((pair["password_utf8"] as! String).utf8)
        )

        let sse = try XCTUnwrap(v["sse"] as? [String: Any])
        let handshakeMsg = ObuntuCrypto.responseMessage(
            nonce: sse["handshake_nonce"] as! String,
            status: 200,
            body: Data("text/event-stream".utf8)
        )
        XCTAssertEqual(String(data: handshakeMsg, encoding: .utf8), sse["handshake_message_utf8"] as? String)
        XCTAssertTrue(ObuntuCrypto.verify(
            pubRaw: idPub,
            message: handshakeMsg,
            rawSig64: try XCTUnwrap(ObuntuCrypto.unb64u(sse["handshake_sig_b64u"] as! String))
        ))

        let frames = try XCTUnwrap(sse["frames"] as? [String: String])
        let cardFrame = try XCTUnwrap(frames["card"])
        let cardDataLine = try XCTUnwrap(cardFrame.split(separator: "\n").first { $0.hasPrefix("data:") })
        let cardJson = String(cardDataLine.dropFirst(5)).trimmingCharacters(in: .whitespaces)
        guard case .card(let parsedCard)? = CompanionClient.parseSseFrame(eventType: "card", jsonText: cardJson) else {
            XCTFail("Expected parsed SSE card event")
            return
        }
        XCTAssertEqual(parsedCard.kind, "system-auth")
        XCTAssertEqual(parsedCard.program, "pkexec")
    }
}
