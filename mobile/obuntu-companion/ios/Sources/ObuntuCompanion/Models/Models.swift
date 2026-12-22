import Foundation

/// Parsed QR pairing payload supporting both `obp1://pair?...` and `https://host:port/pair#t=...&k=...`.
public struct QrPairingPayload: Equatable, Sendable {
    public let baseUrl: String
    public let token: String
    public let identityFingerprint: String
    public let spkiPinB64u: String?
    /// The computer's other addresses (Wi-Fi, Tailscale, ...), from the QR's `h` list: tried when the first one is unreachable.
    public let altBaseUrls: [String]

    public init(baseUrl: String, token: String, identityFingerprint: String, spkiPinB64u: String? = nil,
                altBaseUrls: [String] = []) {
        self.baseUrl = baseUrl
        self.token = token
        self.identityFingerprint = identityFingerprint
        self.spkiPinB64u = spkiPinB64u
        self.altBaseUrls = altBaseUrls
    }

    /// Every address to try, the QR's own first.
    public var allBaseUrls: [String] { uniqued([baseUrl] + altBaseUrls) }

    /// `h` = comma-separated host:port list ("192.168.1.5:47800,100.64.0.5:47800,[fd7a::1]:47800"); at most six.
    public static func parseAlternates(_ h: String?) -> [String] {
        let parts = (h ?? "").split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let urls = parts.compactMap { hp -> String? in
            var trimmed = hp
            while trimmed.hasSuffix("/") { trimmed.removeLast() }
            let url = "https://" + trimmed
            guard let host = URLComponents(string: url)?.host, !host.isEmpty else { return nil }
            return url
        }
        return Array(urls.prefix(6))
    }

    public static func parse(_ raw: String) -> QrPairingPayload? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, let comps = URLComponents(string: trimmed) else { return nil }
        switch comps.scheme?.lowercased() {
        case "obp1":
            let params = Dictionary(uniqueKeysWithValues: (comps.queryItems ?? []).compactMap { item -> (String, String)? in
                guard let v = item.value else { return nil }
                return (item.name, v)
            })
            guard let uRaw = params["u"]?.trimmingCharacters(in: CharacterSet(charactersIn: "/")),
                  uRaw.hasPrefix("https://"),
                  let t = params["t"], t.count >= 8,
                  let k = params["k"], k.count >= 16 else {
                return nil
            }
            let pin = params["pin"].flatMap { $0.isEmpty ? nil : $0 }
            return QrPairingPayload(baseUrl: uRaw, token: t, identityFingerprint: k, spkiPinB64u: pin,
                                    altBaseUrls: parseAlternates(params["h"]))

        case "https":
            guard let host = comps.host, !host.isEmpty, let fragment = comps.fragment else { return nil }
            var fragComps = URLComponents()
            fragComps.query = fragment
            let params = Dictionary(uniqueKeysWithValues: (fragComps.queryItems ?? []).compactMap { item -> (String, String)? in
                guard let v = item.value else { return nil }
                return (item.name, v)
            })
            guard let t = params["t"], t.count >= 8, let k = params["k"], k.count >= 16 else { return nil }
            let formattedHost = host.contains(":") && !host.hasPrefix("[") ? "[\(host)]" : host
            let portPart = comps.port.map { ":\($0)" } ?? ""
            let pin = params["pin"].flatMap { $0.isEmpty ? nil : $0 }
            return QrPairingPayload(
                baseUrl: "https://\(formattedHost)\(portPart)",
                token: t,
                identityFingerprint: k,
                spkiPinB64u: pin,
                altBaseUrls: parseAlternates(params["h"])
            )
        default:
            return nil
        }
    }
}

public struct PairedHost: Codable, Identifiable, Equatable, Sendable {
    public var id: String { deviceId }
    public let deviceId: String
    public let deviceName: String
    public var baseUrl: String
    public let keyTag: String
    public let srvPubB64u: String
    public let encPubB64u: String
    public var tlsCertSha256: String
    public var tlsSpkiPin: String
    public let loginUser: String
    /// The computer's ML-KEM-768 key (signature-checked); nil when it offers only P-256. Optional so hosts saved by
    /// older versions still decode. Once set, a sign-in reply without it is refused (downgrade).
    public var kemPubB64u: String?
    public var quantumSafeOffered: Bool { !(kemPubB64u ?? "").isEmpty }
    /// The computer's other addresses (Wi-Fi / Tailscale): the app switches to one when `baseUrl` stops answering.
    /// Optional so hosts saved by older versions still decode.
    public var altBaseUrls: [String]?

    /// The same computer reached at its next address (round robin over baseUrl + altBaseUrls); nil with only one.
    public func nextAddress() -> PairedHost? {
        let all = uniqued([baseUrl] + (altBaseUrls ?? []))
        guard all.count > 1 else { return nil }
        var moved = self
        moved.baseUrl = all[1]
        moved.altBaseUrls = Array(all.dropFirst(2)) + [all[0]]
        return moved
    }

    public init(
        deviceId: String,
        deviceName: String,
        baseUrl: String,
        keyTag: String,
        srvPubB64u: String,
        encPubB64u: String,
        tlsCertSha256: String = "",
        tlsSpkiPin: String = "",
        loginUser: String = "",
        kemPubB64u: String? = nil,
        altBaseUrls: [String]? = nil
    ) {
        self.deviceId = deviceId
        self.deviceName = deviceName
        self.baseUrl = baseUrl
        self.keyTag = keyTag
        self.srvPubB64u = srvPubB64u
        self.encPubB64u = encPubB64u
        self.tlsCertSha256 = tlsCertSha256
        self.tlsSpkiPin = tlsSpkiPin
        self.loginUser = loginUser
        self.kemPubB64u = kemPubB64u
        self.altBaseUrls = altBaseUrls
    }
}

/// The list without repeats, first occurrence kept.
func uniqued(_ list: [String]) -> [String] {
    var seen = Set<String>()
    return list.filter { seen.insert($0).inserted }
}

public struct CardScope: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let label: String
    public let detail: String
    public let checked: Bool
}

public struct CardDetail: Codable, Equatable, Sendable {
    public let label: String
    public let value: String
}

public struct CompanionCard: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let kind: String
    public let seen: String
    public let summary: String
    public let reason: String?
    public let agentReason: String?
    public let client: String?
    public let deadline: Double?
    public let label: String?
    public let secretKind: String?
    public let actionId: String?
    public let program: String?
    public let account: String?
    public let notice: String?
    public let warn: String?
    public let allowLabel: String?
    public let denyLabel: String?
    public let canRemember: Bool?
    public let rememberNote: String?
    public let scopes: [CardScope]?
    public let details: [CardDetail]?

    public init(
        id: String,
        kind: String,
        seen: String,
        summary: String,
        reason: String? = nil,
        agentReason: String? = nil,
        client: String? = nil,
        deadline: Double? = nil,
        label: String? = nil,
        secretKind: String? = nil,
        actionId: String? = nil,
        program: String? = nil,
        account: String? = nil,
        notice: String? = nil,
        warn: String? = nil,
        allowLabel: String? = nil,
        denyLabel: String? = nil,
        canRemember: Bool? = nil,
        rememberNote: String? = nil,
        scopes: [CardScope]? = nil,
        details: [CardDetail]? = nil
    ) {
        self.id = id
        self.kind = kind
        self.seen = seen
        self.summary = summary
        self.reason = reason
        self.agentReason = agentReason
        self.client = client
        self.deadline = deadline
        self.label = label
        self.secretKind = secretKind
        self.actionId = actionId
        self.program = program
        self.account = account
        self.notice = notice
        self.warn = warn
        self.allowLabel = allowLabel
        self.denyLabel = denyLabel
        self.canRemember = canRemember
        self.rememberNote = rememberNote
        self.scopes = scopes
        self.details = details
    }

    enum CodingKeys: String, CodingKey {
        case id, kind, seen, summary, reason, client, deadline, label, program, account, notice, warn, scopes, details
        case agentReason = "agent_reason"
        case secretKind = "secret_kind"
        case actionId = "action_id"
        case allowLabel = "allow_label"
        case denyLabel = "deny_label"
        case canRemember = "can_remember"
        case rememberNote = "remember_note"
    }

    public var isPasswordCard: Bool {
        kind == "system-auth" || kind == "secret" || kind == "password"
    }

    public var isOsPrompt: Bool {
        kind == "system-auth" || kind == "usb-auth" || kind == "os-permission"
    }

    public var requiresBiometric: Bool {
        kind == "system-auth" || kind == "usb-auth" || kind == "secret" || kind == "password"
    }

    public var displayTitle: String {
        switch kind {
        case "system-auth": return "Administrator password needed"
        case "usb-auth": return "New USB device"
        case "os-permission": return "Permission needed"
        case "secret", "password": return "Password needed"
        case "access": return (client?.isEmpty == false) ? "\(client!) wants access" : "Access request"
        default: return "Please confirm"
        }
    }
}

public struct DesktopNotification: Codable, Identifiable, Equatable, Sendable {
    public let id: Int
    public let app: String
    public let title: String
    public let body: String
    public let urgency: Int
    public let onScreen: Bool

    enum CodingKeys: String, CodingKey {
        case id, app, title, body, urgency
        case onScreen = "on_screen"
    }
}

public struct NativeInfo: Codable, Equatable, Sendable {
    public let protocolVersion: Int
    public let deviceId: String
    public let deviceName: String
    public let identityFingerprint: String
    public let tlsCertSha256: String
    public let tlsSpkiSha256: String
    public let tlsSpkiPin: String
    public let supportedCardKinds: [String]
    public let ssePath: String
    public let polkitEnabled: Bool
    public let polkitAllowed: Bool
    public let screenLocked: Bool
    public let allowWhileLocked: Bool
    public let promptsActive: Bool
    public let promptsReason: String

    enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol_version"
        case deviceId = "device_id"
        case deviceName = "device_name"
        case identityFingerprint = "identity_fingerprint"
        case tlsCertSha256 = "tls_cert_sha256"
        case tlsSpkiSha256 = "tls_spki_sha256"
        case tlsSpkiPin = "tls_spki_pin"
        case supportedCardKinds = "supported_card_kinds"
        case ssePath = "sse_path"
        case polkitEnabled = "polkit_enabled"
        case polkitAllowed = "polkit_allowed"
        case screenLocked = "screen_locked"
        case allowWhileLocked = "allow_while_locked"
        case promptsActive = "prompts_active"
        case promptsReason = "prompts_reason"
    }
}

public enum SseEvent: Equatable, Sendable {
    case hello(device: String, name: String, polkit: Bool, locked: Bool)
    case card(CompanionCard)
    case cleared(id: String, reason: String)
    case notification([DesktopNotification])
    case ping(Double)
}

public enum ConnectionStatus: String, Sendable {
    case disconnected
    case connecting
    case connected
    case unpaired
    case error
}
