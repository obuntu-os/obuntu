import Combine
import Foundation
#if canImport(UserNotifications)
import UserNotifications
#endif

public struct CompanionClientError: Error, LocalizedError {
    public let status: Int
    public let message: String
    public let removed: Bool

    public init(status: Int, message: String, removed: Bool = false) {
        self.status = status
        self.message = message
        self.removed = removed
    }

    public var errorDescription: String? { message }
}

public struct PairKeyInfo: Sendable {
    public let user: String
    public let srvPubRaw: Data
    public let encPubRaw: Data
    public var kemPubRaw: Data? = nil
    /// The address that answered (the QR's first, or one of its others).
    public var baseUrl: String = ""
}

/// The computer's ML-KEM-768 key from a reply, only when its identity key signed it; nil when none is offered.
func trustedKem(srvPubRaw: Data, _ obj: [String: Any]) throws -> Data? {
    guard let kemB64 = obj["kem_pub"] as? String, !kemB64.isEmpty else { return nil }
    guard let kem = ObuntuCrypto.unb64u(kemB64), kem.count == ObuntuCrypto.mlkem768PubLen,
          let sig = ObuntuCrypto.unb64u((obj["kem_sig"] as? String) ?? ""),
          ObuntuCrypto.verify(pubRaw: srvPubRaw, message: ObuntuCrypto.kemMessage(kem), rawSig64: sig) else {
        throw CompanionClientError(status: 502, message: "The computer's post-quantum key could not be verified.")
    }
    return kem
}

/// Async URLSession + SSE client for Obuntu Companion.
/// Subscribes to `GET /api/events` via `URLSession.bytes(for:)` with exponential backoff
/// and posts interactive `UNUserNotificationCenter` local notifications with Approve/Deny actions.
@MainActor
public final class CompanionClient: ObservableObject {
    @Published public private(set) var hosts: [PairedHost] = []
    @Published public private(set) var activeHost: PairedHost?
    @Published public private(set) var status: ConnectionStatus = .disconnected
    @Published public private(set) var statusDetail: String = "Not connected"
    @Published public private(set) var activeCard: CompanionCard?
    @Published public private(set) var notifications: [DesktopNotification] = []
    @Published public private(set) var nativeInfo: NativeInfo?

    private let store: KeychainStore
    private var sessionToken: String?
    private var streamTask: Task<Void, Never>?

    public static let promptCategoryId = "OBUNTU_PROMPT_CATEGORY"
    public static let approveActionId = "OBUNTU_APPROVE_ACTION"
    public static let denyActionId = "OBUNTU_DENY_ACTION"

    public init(store: KeychainStore = .shared) {
        self.store = store
        let loaded = store.loadHosts()
        self.hosts = loaded
        self.activeHost = loaded.first
        registerNotificationCategories()
    }

    // ---- Pairing

    /// Asks the computer for its keys at each address in the QR (Wi-Fi, Tailscale, ...) until one answers. Only an
    /// unreachable address moves on to the next: a wrong key or a refusal stops at once.
    public func fetchPairKey(qr: QrPairingPayload) async throws -> PairKeyInfo {
        let urls = qr.allBaseUrls.filter { PinnedSessionDelegate.isPrivateOrTailscaleURL($0) }
        guard !urls.isEmpty else {
            throw CompanionClientError(status: 400, message: "Refusing to pair over a non-private network address.")
        }
        var lastError: Error = CompanionClientError(status: 0, message: "Could not reach computer.")
        for url in urls {
            do {
                return try await fetchPairKey(qr: qr, at: url, timeout: urls.count > 1 ? 4 : 15)
            } catch let err as URLError {
                lastError = err
            }
        }
        throw lastError
    }

    private func fetchPairKey(qr: QrPairingPayload, at baseUrl: String, timeout: TimeInterval) async throws -> PairKeyInfo {
        let session = makeSession(pin: TlsPinSpec(
            expectedSpkiPin: qr.spkiPinB64u,
            expectedIdentityFingerprint: qr.identityFingerprint
        ))
        defer { session.finishTasksAndInvalidate() }

        guard let url = URL(string: baseUrl + "/api/pairkey") else {
            throw CompanionClientError(status: 400, message: "Invalid host URL")
        }
        var keyReq = URLRequest(url: url)
        keyReq.timeoutInterval = timeout
        let (data, response) = try await session.data(for: keyReq)
        let http = response as? HTTPURLResponse
        guard http?.statusCode == 200 else {
            throw CompanionClientError(status: http?.statusCode ?? 0, message: "Could not reach computer.")
        }
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let srvB64 = obj["srv_pub"] as? String,
              let encB64 = obj["enc_pub"] as? String,
              let sigB64 = obj["enc_sig"] as? String,
              let srvPub = ObuntuCrypto.unb64u(srvB64),
              let encPub = ObuntuCrypto.unb64u(encB64),
              let encSig = ObuntuCrypto.unb64u(sigB64) else {
            throw CompanionClientError(status: 502, message: "Malformed pairing key response.")
        }
        guard ObuntuCrypto.fingerprint(identityPubRaw: srvPub) == qr.identityFingerprint,
              ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.encMessage(encPub), rawSig64: encSig) else {
            throw CompanionClientError(status: 502, message: "This is not the computer in the QR code.")
        }
        return PairKeyInfo(user: (obj["user"] as? String) ?? "", srvPubRaw: srvPub, encPubRaw: encPub,
                           kemPubRaw: try trustedKem(srvPubRaw: srvPub, obj), baseUrl: baseUrl)
    }

    public func pair(qr: QrPairingPayload, deviceName: String, loginPassword: String) async throws -> PairedHost {
        let pk = try await fetchPairKey(qr: qr)
        let keyTag = "obuntu_\(UUID().uuidString.prefix(12))"
        let signingKey = try store.createOrLoadSigningKey(tag: keyTag)
        let nonce = ObuntuCrypto.nonce()
        let cleanName = String(deviceName.trimmingCharacters(in: .whitespacesAndNewlines).prefix(32))
        let finalName = cleanName.isEmpty ? "iPhone" : cleanName
        let sig = try signingKey.sign(ObuntuCrypto.pairMessage(token: qr.token, name: finalName, nonce: nonce))
        let pwBlob = try ObuntuCrypto.encryptPasswordFor(
            encPubRaw: pk.encPubRaw,
            kemPubRaw: pk.kemPubRaw,
            password: loginPassword,
            aad: ObuntuCrypto.pairBind(token: qr.token, nonce: nonce)
        ).blob

        let payload: [String: String] = [
            "token": qr.token,
            "name": finalName,
            "pub": ObuntuCrypto.b64u(signingKey.publicKeyRaw),
            "nonce": nonce,
            "sig": ObuntuCrypto.b64u(sig),
            "pw": ObuntuCrypto.b64u(pwBlob),
        ]
        let body = try JSONSerialization.data(withJSONObject: payload)
        let session = makeSession(pin: TlsPinSpec(expectedSpkiPin: qr.spkiPinB64u, expectedIdentityPubRaw: pk.srvPubRaw))
        defer { session.finishTasksAndInvalidate() }

        var req = URLRequest(url: URL(string: pk.baseUrl + "/api/pair")!)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.httpBody = body

        let (data, response) = try await session.data(for: req)
        let http = response as? HTTPURLResponse
        let statusCode = http?.statusCode ?? 0
        let obj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
        if statusCode == 403 && (obj["error"] as? String) == "password" {
            throw CompanionClientError(status: 403, message: "That password is not right for the computer. Try again.")
        }
        if statusCode == 409 {
            throw CompanionClientError(status: 409, message: (obj["error"] as? String) ?? "Too many phones are paired.")
        }
        if statusCode == 429 {
            throw CompanionClientError(status: 429, message: (obj["error"] as? String) ?? "Too many attempts. Wait five minutes.")
        }
        guard statusCode == 200 else {
            throw CompanionClientError(status: statusCode, message: "Pairing code expired or rejected.")
        }

        guard let devId = obj["device"] as? String,
              let srvB64 = obj["srv_pub"] as? String,
              let encB64 = obj["enc_pub"] as? String,
              let encSigB64 = obj["enc_sig"] as? String,
              let srvPub = ObuntuCrypto.unb64u(srvB64),
              let encPub = ObuntuCrypto.unb64u(encB64),
              let encSig = ObuntuCrypto.unb64u(encSigB64),
              let srvSigB64 = http?.value(forHTTPHeaderField: "X-Srv-Sig"),
              let srvSig = ObuntuCrypto.unb64u(srvSigB64),
              ObuntuCrypto.fingerprint(identityPubRaw: srvPub) == qr.identityFingerprint,
              ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.responseMessage(nonce: nonce, status: statusCode, body: data), rawSig64: srvSig),
              ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.encMessage(encPub), rawSig64: encSig) else {
            store.deleteSigningKey(tag: keyTag)
            throw CompanionClientError(status: 502, message: "Could not verify computer signature.")
        }

        var host = PairedHost(
            deviceId: devId,
            deviceName: (obj["name"] as? String) ?? finalName,
            baseUrl: pk.baseUrl,
            keyTag: keyTag,
            srvPubB64u: srvB64,
            encPubB64u: encB64,
            tlsSpkiPin: qr.spkiPinB64u ?? "",
            loginUser: pk.user,
            kemPubB64u: (try trustedKem(srvPubRaw: srvPub, obj)).map { ObuntuCrypto.b64u($0) },
            altBaseUrls: qr.allBaseUrls.filter { $0 != pk.baseUrl && PinnedSessionDelegate.isPrivateOrTailscaleURL($0) }
        )
        hosts.removeAll { $0.deviceId == host.deviceId }
        hosts.append(host)
        activeHost = host
        sessionToken = nil
        store.saveHosts(hosts)

        if let info = try? await fetchNativeInfo(for: host) {
            nativeInfo = info
            host.tlsCertSha256 = info.tlsCertSha256
            if !info.tlsSpkiPin.isEmpty { host.tlsSpkiPin = info.tlsSpkiPin }
            hosts = hosts.map { $0.deviceId == host.deviceId ? host : $0 }
            activeHost = host
            store.saveHosts(hosts)
        }
        startEventStream()
        return host
    }

    // ---- Real-time SSE stream (`GET /api/events`)

    public func startEventStream() {
        streamTask?.cancel()
        guard let first = activeHost else {
            status = .disconnected
            statusDetail = "No paired computer"
            return
        }
        streamTask = Task { [weak self] in
            guard let self else { return }
            var host = first
            var backoffNs: UInt64 = 1_000_000_000
            while !Task.isCancelled {
                do {
                    self.status = .connecting
                    self.statusDetail = "Connecting to \(host.baseUrl)"
                    if let info = try? await self.fetchNativeInfo(for: host) {
                        self.nativeInfo = info
                    }
                    try await self.consumeSseOnce(host: host) {
                        backoffNs = 1_000_000_000
                    }
                    self.status = .disconnected
                    self.statusDetail = "Reconnecting..."
                } catch let err as CompanionClientError where err.removed {
                    self.removeLocalHost(host)
                    self.status = .unpaired
                    self.statusDetail = "Unpaired on computer"
                    return
                } catch let err as URLError {
                    if Task.isCancelled { return }
                    // Can't reach it at this address: try its other one next (Wi-Fi <-> Tailscale), so leaving home
                    // or switching networks just works. The identity key and TLS pin are the same at every address.
                    if let moved = host.nextAddress() {
                        host = moved
                        self.hosts = self.hosts.map { $0.deviceId == moved.deviceId ? moved : $0 }
                        if self.activeHost?.deviceId == moved.deviceId { self.activeHost = moved }
                        self.store.saveHosts(self.hosts)
                        backoffNs = 1_000_000_000
                    }
                    self.status = .error
                    self.statusDetail = err.code == .cancelled ? "Reconnecting..." : "Can't reach your computer right now"
                } catch {
                    if Task.isCancelled { return }
                    self.status = .error
                    self.statusDetail = error.localizedDescription
                }
                try? await Task.sleep(nanoseconds: backoffNs)
                backoffNs = min(backoffNs * 2, 30_000_000_000)
            }
        }
    }

    public func stopEventStream() {
        streamTask?.cancel()
        streamTask = nil
    }

    public func selectHost(_ host: PairedHost) {
        activeHost = host
        sessionToken = nil
        activeCard = nil
        notifications = []
        nativeInfo = nil
        startEventStream()
    }

    public func unpair(_ host: PairedHost) async {
        _ = try? await signedRequest(host: host, method: "POST", path: "/api/unpair", bodyObject: [:])
        removeLocalHost(host)
    }

    public func refreshNow() async {
        guard let host = activeHost else { return }
        if let info = try? await fetchNativeInfo(for: host) { nativeInfo = info }
        if let data = try? await signedRequest(host: host, method: "GET", path: "/api/cards", bodyObject: nil),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let cardObj = obj["card"], !(cardObj is NSNull),
               let cardData = try? JSONSerialization.data(withJSONObject: cardObj),
               let card = try? JSONDecoder().decode(CompanionCard.self, from: cardData) {
                activeCard = card
            } else {
                activeCard = nil
            }
        }
        if let data = try? await signedRequest(host: host, method: "GET", path: "/api/notifications", bodyObject: nil),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let items = obj["items"],
           let itemsData = try? JSONSerialization.data(withJSONObject: items),
           let decoded = try? JSONDecoder().decode([DesktopNotification].self, from: itemsData) {
            notifications = decoded
        }
    }

    public func answerCard(
        _ card: CompanionCard,
        decision: String,
        scopes: [String]? = nil,
        remember: String? = nil
    ) async throws {
        guard let host = activeHost else { return }
        var body: [String: Any] = ["id": card.id, "seen": card.seen, "decision": decision]
        if let scopes { body["scopes"] = scopes }
        if let remember { body["remember"] = remember }
        _ = try await signedRequest(host: host, method: "POST", path: "/api/answer", bodyObject: body)
        if activeCard?.id == card.id { activeCard = nil }
        clearLocalPromptNotification()
    }

    public func sendPassword(_ card: CompanionCard, password: String) async throws {
        guard let host = activeHost, let encPub = ObuntuCrypto.unb64u(host.encPubB64u) else {
            throw CompanionClientError(status: 400, message: "No active paired host.")
        }
        _ = try await ensureSession(for: host)          // sign-in first: it may have just learnt the computer's ML-KEM key
        let current = hosts.first { $0.deviceId == host.deviceId } ?? host
        let kem = current.kemPubB64u.flatMap { ObuntuCrypto.unb64u($0) }
        let blob = try ObuntuCrypto.encryptPasswordFor(encPubRaw: encPub, kemPubRaw: kem, password: password, aad: card.id).blob
        let body: [String: Any] = [
            "id": card.id,
            "seen": card.seen,
            "ct": ObuntuCrypto.b64u(blob),
        ]
        _ = try await signedRequest(host: host, method: "POST", path: "/api/password", bodyObject: body)
        if activeCard?.id == card.id { activeCard = nil }
        clearLocalPromptNotification()
    }

    public func fetchNativeInfo(for host: PairedHost) async throws -> NativeInfo {
        let data = try await signedRequest(host: host, method: "GET", path: "/api/native-info", bodyObject: nil)
        return try JSONDecoder().decode(NativeInfo.self, from: data)
    }

    // ---- Internal SSE & signed HTTP transport

    private func consumeSseOnce(host: PairedHost, onConnected: () -> Void) async throws {
        let tok = try await ensureSession(for: host)
        let signingKey = try store.createOrLoadSigningKey(tag: host.keyTag)
        guard let srvPub = ObuntuCrypto.unb64u(host.srvPubB64u) else {
            throw CompanionClientError(status: 500, message: "Invalid pinned server key")
        }

        let path = "/api/events"
        let ts = String(Int(Date().timeIntervalSince1970))
        let nonce = ObuntuCrypto.nonce()
        let sig = try signingKey.sign(ObuntuCrypto.requestMessage(method: "GET", path: path, ts: ts, nonce: nonce, body: Data(), session: tok))

        var req = URLRequest(url: URL(string: host.baseUrl + path)!)
        req.httpMethod = "GET"
        req.timeoutInterval = TimeInterval.infinity
        req.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        req.setValue("Bearer \(tok)", forHTTPHeaderField: "Authorization")
        req.setValue(host.deviceId, forHTTPHeaderField: "X-Device")
        req.setValue(ts, forHTTPHeaderField: "X-Ts")
        req.setValue(nonce, forHTTPHeaderField: "X-Nonce")
        req.setValue(ObuntuCrypto.b64u(sig), forHTTPHeaderField: "X-Sig")

        let session = makeSession(pin: pinFor(host: host))
        defer { session.finishTasksAndInvalidate() }

        let (bytes, response) = try await session.bytes(for: req)
        let http = response as? HTTPURLResponse
        let code = http?.statusCode ?? 0
        if code == 401 {
            sessionToken = nil
            throw CompanionClientError(status: 401, message: "Session expired; reconnecting")
        }
        guard code == 200 else {
            throw CompanionClientError(status: code, message: "Event stream refused (\(code))")
        }
        guard let srvSigB64 = http?.value(forHTTPHeaderField: "X-Srv-Sig"),
              let srvSig = ObuntuCrypto.unb64u(srvSigB64),
              ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.responseMessage(nonce: nonce, status: 200, body: Data("text/event-stream".utf8)), rawSig64: srvSig) else {
            throw CompanionClientError(status: 502, message: "Could not verify event stream signature.")
        }

        onConnected()
        var currentEvent = ""
        var dataLines: [String] = []

        for try await line in bytes.lines {
            if line.isEmpty {
                if !currentEvent.isEmpty, !dataLines.isEmpty {
                    let payload = dataLines.joined(separator: "\n")
                    if let ev = Self.parseSseFrame(eventType: currentEvent, jsonText: payload) {
                        handleSseEvent(ev)
                    }
                }
                currentEvent = ""
                dataLines = []
            } else if line.hasPrefix("event:") {
                currentEvent = line.dropFirst(6).trimmingCharacters(in: .whitespaces)
            } else if line.hasPrefix("data:") {
                let raw = String(line.dropFirst(5))
                dataLines.append(raw.hasPrefix(" ") ? String(raw.dropFirst()) : raw)
            }
        }
    }

    private func handleSseEvent(_ event: SseEvent) {
        switch event {
        case .hello(_, let name, let polkit, let locked):
            status = .connected
            var parts = ["Connected as \(name)"]
            if polkit { parts.append("Root prompts on") }
            if locked { parts.append("Screen locked") }
            statusDetail = parts.joined(separator: " • ")
        case .card(let card):
            activeCard = card
            postLocalPromptNotification(card: card)
        case .cleared(let id, _):
            if activeCard?.id == id || id.isEmpty {
                activeCard = nil
            }
            clearLocalPromptNotification()
        case .notification(let items):
            notifications = items
        case .ping:
            break
        }
    }

    public nonisolated static func parseSseFrame(eventType: String, jsonText: String) -> SseEvent? {
        guard let data = jsonText.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        switch eventType {
        case "hello":
            return .hello(
                device: (obj["device"] as? String) ?? "",
                name: (obj["name"] as? String) ?? "",
                polkit: (obj["polkit"] as? Bool) ?? false,
                locked: (obj["locked"] as? Bool) ?? false
            )
        case "card":
            guard let cardObj = obj["card"],
                  let cardData = try? JSONSerialization.data(withJSONObject: cardObj),
                  let card = try? JSONDecoder().decode(CompanionCard.self, from: cardData) else {
                return nil
            }
            return .card(card)
        case "cleared":
            return .cleared(
                id: (obj["id"] as? String) ?? "",
                reason: (obj["reason"] as? String) ?? "cleared"
            )
        case "notification":
            guard let itemsObj = obj["items"],
                  let itemsData = try? JSONSerialization.data(withJSONObject: itemsObj),
                  let items = try? JSONDecoder().decode([DesktopNotification].self, from: itemsData) else {
                return nil
            }
            return .notification(items)
        case "ping":
            return .ping((obj["ts"] as? Double) ?? 0)
        default:
            return nil
        }
    }

    private func ensureSession(for host: PairedHost) async throws -> String {
        if let tok = sessionToken { return tok }
        let (statusCode, data, verified) = try await rawSignedFetch(host: host, method: "POST", path: "/api/session", bodyObject: [:], session: "")
        if statusCode == 401 {
            throw CompanionClientError(status: 401, message: "This phone was unpaired on the computer.", removed: true)
        }
        guard statusCode == 200, verified,
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let tok = obj["session"] as? String,
              let encB64 = obj["enc_pub"] as? String,
              let encSigB64 = obj["enc_sig"] as? String,
              encB64 == host.encPubB64u,
              let srvPub = ObuntuCrypto.unb64u(host.srvPubB64u),
              let encPub = ObuntuCrypto.unb64u(encB64),
              let encSig = ObuntuCrypto.unb64u(encSigB64),
              ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.encMessage(encPub), rawSig64: encSig) else {
            throw CompanionClientError(status: statusCode, message: "Could not verify computer during sign-in.")
        }
        // The ML-KEM key must stay what was pinned: dropping it would quietly downgrade passwords to P-256 alone.
        let kemNow = try trustedKem(srvPubRaw: srvPub, obj)
        if let pinned = host.kemPubB64u, !pinned.isEmpty {
            guard let k = kemNow, ObuntuCrypto.b64u(k) == pinned else {
                throw CompanionClientError(status: 502, message: "The computer's post-quantum key changed or disappeared.")
            }
        } else if let k = kemNow, let i = hosts.firstIndex(where: { $0.deviceId == host.deviceId }) {
            // paired before the computer offered it: learn it now (signed by the pinned identity key) and keep it
            hosts[i].kemPubB64u = ObuntuCrypto.b64u(k)
            if activeHost?.deviceId == host.deviceId { activeHost = hosts[i] }
            store.saveHosts(hosts)
        }
        sessionToken = tok
        return tok
    }

    private func signedRequest(
        host: PairedHost,
        method: String,
        path: String,
        bodyObject: [String: Any]?,
        retried: Bool = false
    ) async throws -> Data {
        let tok = try await ensureSession(for: host)
        let (code, data, verified) = try await rawSignedFetch(host: host, method: method, path: path, bodyObject: bodyObject, session: tok)
        if code == 401 {
            let errObj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            sessionToken = nil
            if (errObj["error"] as? String) == "session", !retried {
                return try await signedRequest(host: host, method: method, path: path, bodyObject: bodyObject, retried: true)
            }
            throw CompanionClientError(status: 401, message: "This phone was unpaired on the computer.", removed: true)
        }
        guard code == 200 else {
            let errObj = (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
            throw CompanionClientError(status: code, message: (errObj["error"] as? String) ?? "Request failed (\(code))")
        }
        guard verified else {
            throw CompanionClientError(status: 502, message: "Could not verify computer signature.")
        }
        return data
    }

    private func rawSignedFetch(
        host: PairedHost,
        method: String,
        path: String,
        bodyObject: [String: Any]?,
        session: String
    ) async throws -> (Int, Data, Bool) {
        let signingKey = try store.createOrLoadSigningKey(tag: host.keyTag)
        guard let srvPub = ObuntuCrypto.unb64u(host.srvPubB64u) else {
            throw CompanionClientError(status: 500, message: "Invalid pinned key")
        }
        let bodyData = try bodyObject.map { try JSONSerialization.data(withJSONObject: $0) } ?? Data()
        let ts = String(Int(Date().timeIntervalSince1970))
        let nonce = ObuntuCrypto.nonce()
        let sig = try signingKey.sign(ObuntuCrypto.requestMessage(method: method, path: path, ts: ts, nonce: nonce, body: bodyData, session: session))

        var req = URLRequest(url: URL(string: host.baseUrl + path)!)
        req.httpMethod = method
        req.setValue(host.deviceId, forHTTPHeaderField: "X-Device")
        req.setValue(ts, forHTTPHeaderField: "X-Ts")
        req.setValue(nonce, forHTTPHeaderField: "X-Nonce")
        req.setValue(ObuntuCrypto.b64u(sig), forHTTPHeaderField: "X-Sig")
        if !session.isEmpty { req.setValue("Bearer \(session)", forHTTPHeaderField: "Authorization") }
        if bodyObject != nil {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            req.httpBody = bodyData
        }

        let urlSession = makeSession(pin: pinFor(host: host))
        defer { urlSession.finishTasksAndInvalidate() }
        let (data, resp) = try await urlSession.data(for: req)
        let http = resp as? HTTPURLResponse
        let code = http?.statusCode ?? 0
        let srvSig = http?.value(forHTTPHeaderField: "X-Srv-Sig").flatMap(ObuntuCrypto.unb64u)
        let verified = srvSig.map {
            ObuntuCrypto.verify(pubRaw: srvPub, message: ObuntuCrypto.responseMessage(nonce: nonce, status: code, body: data), rawSig64: $0)
        } ?? false
        return (code, data, verified)
    }

    private func pinFor(host: PairedHost) -> TlsPinSpec {
        TlsPinSpec(
            expectedCertSha256Hex: host.tlsCertSha256.isEmpty ? nil : host.tlsCertSha256,
            expectedSpkiPin: host.tlsSpkiPin.isEmpty ? nil : host.tlsSpkiPin,
            expectedIdentityPubRaw: ObuntuCrypto.unb64u(host.srvPubB64u)
        )
    }

    private func makeSession(pin: TlsPinSpec) -> URLSession {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.waitsForConnectivity = false
        return URLSession(configuration: cfg, delegate: PinnedSessionDelegate(pin: pin), delegateQueue: nil)
    }

    private func removeLocalHost(_ host: PairedHost) {
        stopEventStream()
        store.deleteSigningKey(tag: host.keyTag)
        hosts.removeAll { $0.deviceId == host.deviceId }
        store.saveHosts(hosts)
        if activeHost?.deviceId == host.deviceId {
            activeHost = hosts.first
            sessionToken = nil
            activeCard = nil
            notifications = []
            nativeInfo = nil
        }
    }

    // ---- Interactive UNUserNotificationCenter local alerts

    private func registerNotificationCategories() {
        #if canImport(UserNotifications) && os(iOS)
        let approve = UNNotificationAction(identifier: Self.approveActionId, title: "Approve", options: [.authenticationRequired])
        let deny = UNNotificationAction(identifier: Self.denyActionId, title: "Deny", options: [.destructive])
        let category = UNNotificationCategory(
            identifier: Self.promptCategoryId,
            actions: [approve, deny],
            intentIdentifiers: [],
            options: [.customDismissAction]
        )
        UNUserNotificationCenter.current().setNotificationCategories([category])
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge]) { _, _ in }
        #endif
    }

    private func postLocalPromptNotification(card: CompanionCard) {
        #if canImport(UserNotifications) && os(iOS)
        let content = UNMutableNotificationContent()
        content.title = card.displayTitle
        content.body = card.summary
        content.sound = .default
        content.userInfo = ["card_id": card.id, "card_seen": card.seen, "card_kind": card.kind]
        if !card.isPasswordCard && card.kind != "access" && card.kind != "usb-auth" {
            content.categoryIdentifier = Self.promptCategoryId
        }
        let req = UNNotificationRequest(identifier: "obuntu.active.prompt", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(req, withCompletionHandler: nil)
        #endif
    }

    private func clearLocalPromptNotification() {
        #if canImport(UserNotifications) && os(iOS)
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ["obuntu.active.prompt"])
        #endif
    }
}
