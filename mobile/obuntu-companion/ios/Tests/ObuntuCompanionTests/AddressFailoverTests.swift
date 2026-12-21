import Foundation
import XCTest
#if canImport(ObuntuCompanionCore)
@testable import ObuntuCompanionCore
#else
@testable import ObuntuCompanion
#endif

/// The pairing QR lists every address of the computer (`h=`: Wi-Fi, Tailscale, ...); the app keeps them and moves to
/// the next one when the current one stops answering. Same cases as the Android test.
final class AddressFailoverTests: XCTestCase {
    func testPairingLinkCarriesEveryAddress() throws {
        let qr = try XCTUnwrap(QrPairingPayload.parse(
            "https://192.168.1.9:47800/pair#t=TOKEN12345&k=abcdefghijklmnopqrstuv&h=100.64.1.2:47800,[fd7a:115c:a1e0::1]:47800"))
        XCTAssertEqual(qr.allBaseUrls,
                       ["https://192.168.1.9:47800", "https://100.64.1.2:47800", "https://[fd7a:115c:a1e0::1]:47800"])
        let noAlt = try XCTUnwrap(QrPairingPayload.parse("https://192.168.1.9:47800/pair#t=TOKEN12345&k=abcdefghijklmnopqrstuv"))
        XCTAssertEqual(noAlt.allBaseUrls, ["https://192.168.1.9:47800"])
        let native = try XCTUnwrap(QrPairingPayload.parse(
            "obp1://pair?u=https://192.168.1.9:47800&t=TOKEN12345&k=abcdefghijklmnopqrstuv&h=100.64.1.2:47800"))
        XCTAssertEqual(native.allBaseUrls, ["https://192.168.1.9:47800", "https://100.64.1.2:47800"])
    }

    func testAlternatesAreCappedAndDeduplicated() {
        let many = (1...9).map { "10.0.0.\($0):47800" }.joined(separator: ",")
        XCTAssertEqual(QrPairingPayload.parseAlternates(many).count, 6)
        XCTAssertEqual(QrPairingPayload.parseAlternates(" , ,"), [])
        let qr = QrPairingPayload(baseUrl: "https://10.0.0.1:47800", token: "TOKEN12345", identityFingerprint: "abcdefghijklmnop",
                                  altBaseUrls: ["https://10.0.0.1:47800", "https://10.0.0.2:47800"])
        XCTAssertEqual(qr.allBaseUrls, ["https://10.0.0.1:47800", "https://10.0.0.2:47800"])
    }

    func testTheAppSwitchesAddressAndRemembersIt() throws {
        let host = PairedHost(deviceId: "0123456789abcdef", deviceName: "PC", baseUrl: "https://192.168.1.9:47800",
                              keyTag: "k", srvPubB64u: "s", encPubB64u: "e", altBaseUrls: ["https://100.64.1.2:47800"])
        let moved = try XCTUnwrap(host.nextAddress())
        XCTAssertEqual(moved.baseUrl, "https://100.64.1.2:47800")
        XCTAssertEqual(moved.altBaseUrls, ["https://192.168.1.9:47800"])
        XCTAssertEqual(moved.nextAddress()?.baseUrl, "https://192.168.1.9:47800")
        var single = host
        single.altBaseUrls = nil
        XCTAssertNil(single.nextAddress())
        // survives saving, and a host saved by an older version (no altBaseUrls) still loads
        XCTAssertEqual(try JSONDecoder().decode(PairedHost.self, from: JSONEncoder().encode(moved)), moved)
        var old = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(single)) as? [String: Any])
        old.removeValue(forKey: "altBaseUrls")
        let legacy = try JSONDecoder().decode(PairedHost.self, from: JSONSerialization.data(withJSONObject: old))
        XCTAssertNil(legacy.altBaseUrls)
    }
}
