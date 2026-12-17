import SwiftUI
import UserNotifications

@main
struct ObuntuCompanionApp: App {
    @StateObject private var client = CompanionClient()
    @State private var pendingPairingUri: String = ""
    @State private var showPairingSheet: Bool = false

    init() {
        UNUserNotificationCenter.current().delegate = NotificationActionRouter.shared
    }

    var body: some Scene {
        WindowGroup {
            ContentView(
                client: client,
                pendingPairingUri: $pendingPairingUri,
                showPairingSheet: $showPairingSheet
            )
            .preferredColorScheme(.dark)
            .onAppear {
                NotificationActionRouter.shared.client = client
                if client.activeHost != nil {
                    client.startEventStream()
                }
            }
            .onOpenURL { url in
                if url.scheme?.lowercased() == "obp1" {
                    pendingPairingUri = url.absoluteString
                    showPairingSheet = true
                }
            }
        }
    }
}

/// Bridges interactive UNUserNotificationCenter Approve / Deny actions back to CompanionClient.
final class NotificationActionRouter: NSObject, UNUserNotificationCenterDelegate {
    static let shared = NotificationActionRouter()
    weak var client: CompanionClient?

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        [.banner, .sound, .list]
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse
    ) async {
        let info = response.notification.request.content.userInfo
        guard let cardId = info["card_id"] as? String,
              let seen = info["card_seen"] as? String,
              let kind = info["card_kind"] as? String else {
            return
        }
        let decision: String?
        switch response.actionIdentifier {
        case CompanionClient.approveActionId: decision = "approve"
        case CompanionClient.denyActionId: decision = "deny"
        default: decision = nil
        }
        guard let dec = decision, let client = self.client else { return }
        let stub = CompanionCard(
            id: cardId, kind: kind, seen: seen, summary: "",
            reason: nil, agentReason: nil, client: nil, deadline: nil,
            label: nil, secretKind: nil, actionId: nil, program: nil,
            account: nil, notice: nil, warn: nil, allowLabel: nil,
            denyLabel: nil, canRemember: nil, rememberNote: nil,
            scopes: nil, details: nil
        )
        try? await client.answerCard(stub, decision: dec)
    }
}
