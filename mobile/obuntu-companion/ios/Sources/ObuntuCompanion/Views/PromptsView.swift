import SwiftUI

/// Live Prompts & Root Password screen.
/// Renders `system-auth` (polkit / sudo), `usb-auth`, `os-permission`, `access`, `approval`/`plain`,
/// and `password`/`secret` prompts with Face ID / Touch ID gating and a 900ms anti-tapjacking guard.
struct PromptsView: View {
    @ObservedObject var client: CompanionClient

    @State private var passwordInput: String = ""
    @State private var selectedScopes: Set<String> = []
    @State private var rememberAlways: Bool = false
    @State private var guardUnlocked: Bool = false
    @State private var sending: Bool = false
    @State private var feedback: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                statusHeader

                if let card = client.activeCard {
                    cardView(card)
                } else {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("No Active Prompt")
                            .font(.headline)
                        Text("Subscribed to real-time encrypted events (/api/events). Permission cards, USB prompts, and administrator password requests appear here immediately.")
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }
                    .padding()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color(white: 0.1), in: RoundedRectangle(cornerRadius: 14))
                }
            }
            .padding()
        }
        .navigationTitle("Obuntu Companion")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Sync") {
                    Task { await client.refreshNow() }
                }
            }
        }
        .onChange(of: client.activeCard?.id) { _ in
            resetForCard(client.activeCard)
        }
        .onAppear {
            resetForCard(client.activeCard)
        }
    }

    private var statusHeader: some View {
        HStack {
            Circle()
                .fill(statusColor)
                .frame(width: 10, height: 10)
            VStack(alignment: .leading, spacing: 2) {
                Text(client.status.rawValue.capitalized)
                    .font(.subheadline.weight(.semibold))
                Text(client.statusDetail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
        }
        .padding(12)
        .background(Color(white: 0.1), in: RoundedRectangle(cornerRadius: 12))
    }

    private var statusColor: Color {
        switch client.status {
        case .connected: return .green
        case .connecting: return .yellow
        default: return .red
        }
    }

    @ViewBuilder
    private func cardView(_ card: CompanionCard) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(card.displayTitle)
                .font(.title3.weight(.bold))
                .foregroundStyle(card.isOsPrompt ? Color.yellow : Color.primary)

            Text(card.summary)
                .font(.body)

            if let program = card.program, !program.isEmpty {
                LabeledContent("Asked by", value: program)
            }
            if let account = card.account, !account.isEmpty {
                LabeledContent("Account", value: account)
            }
            if let actionId = card.actionId, !actionId.isEmpty {
                LabeledContent("Action", value: actionId)
            }
            if let reason = card.reason, !reason.isEmpty {
                LabeledContent("Reason", value: reason)
            }
            ForEach(card.details ?? [], id: \.label) { item in
                LabeledContent(item.label, value: item.value)
            }

            if let warn = card.warn, !warn.isEmpty {
                Text(warn).font(.subheadline).foregroundStyle(.red)
            }
            if let notice = card.notice, !notice.isEmpty {
                Text(notice).font(.subheadline).foregroundStyle(.yellow)
            }

            if card.kind == "access", let scopes = card.scopes {
                ForEach(scopes) { scope in
                    Toggle(isOn: Binding(
                        get: { selectedScopes.contains(scope.id) },
                        set: { on in
                            if on { selectedScopes.insert(scope.id) } else { selectedScopes.remove(scope.id) }
                        }
                    )) {
                        VStack(alignment: .leading) {
                            Text(scope.label)
                            if !scope.detail.isEmpty {
                                Text(scope.detail).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if card.canRemember == true {
                    Toggle("Always allow this app", isOn: $rememberAlways)
                }
            }

            if card.isPasswordCard {
                let placeholder = card.kind == "system-auth"
                    ? "Password for \(card.account ?? "administrator")"
                    : "Password for \(card.label ?? "request")"
                SecureField(placeholder, text: $passwordInput)
                    .textFieldStyle(.roundedBorder)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                Text("Encrypted on this iPhone (ECDH P-256 + AES-256-GCM, AAD-bound). Never stored here. The laptop screen stays locked.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack(spacing: 10) {
                if card.isPasswordCard {
                    Button(card.kind == "system-auth" ? "Authenticate" : "Send Privately") {
                        submitPassword(card)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(!guardUnlocked || sending || passwordInput.isEmpty)
                } else {
                    let approveTitle = card.allowLabel?.isEmpty == false
                        ? card.allowLabel!
                        : ((card.kind == "usb-auth" || card.kind == "access") ? "Allow" : "Approve")
                    Button(approveTitle) {
                        submitDecision(card, decision: "approve")
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(!guardUnlocked || sending)
                }

                let denyTitle = card.denyLabel?.isEmpty == false
                    ? card.denyLabel!
                    : (card.kind == "system-auth" ? "Cancel" : (card.kind == "usb-auth" ? "Block" : "Deny"))
                Button(denyTitle, role: .destructive) {
                    passwordInput = ""
                    submitDecision(card, decision: "deny")
                }
                .buttonStyle(.bordered)
                .disabled(sending)
            }

            if !card.isOsPrompt {
                Button("Stop Action", role: .destructive) {
                    passwordInput = ""
                    submitDecision(card, decision: "abort")
                }
                .buttonStyle(.bordered)
                .disabled(sending)
            }

            if let feedback {
                Text(feedback).font(.footnote).foregroundStyle(.red)
            }
        }
        .padding()
        .background(Color(white: 0.1), in: RoundedRectangle(cornerRadius: 14))
        .overlay(
            RoundedRectangle(cornerRadius: 14)
                .stroke(card.kind == "system-auth" ? Color.yellow.opacity(0.6) : Color.white.opacity(0.15), lineWidth: 1.5)
        )
    }

    private func resetForCard(_ card: CompanionCard?) {
        passwordInput = ""
        feedback = nil
        rememberAlways = false
        selectedScopes = Set((card?.scopes ?? []).filter(\.checked).map(\.id))
        guardUnlocked = false
        guard let id = card?.id else { return }
        Task {
            try? await Task.sleep(nanoseconds: 900_000_000)
            if client.activeCard?.id == id {
                guardUnlocked = true
            }
        }
    }

    private func submitPassword(_ card: CompanionCard) {
        let pw = passwordInput
        passwordInput = ""
        sending = true
        feedback = nil
        Task {
            defer { sending = false }
            do {
                try await BiometricGate.authenticate(reason: "Authenticate to send encrypted password to Obuntu")
                try await client.sendPassword(card, password: pw)
            } catch {
                feedback = error.localizedDescription
            }
        }
    }

    private func submitDecision(_ card: CompanionCard, decision: String) {
        sending = true
        feedback = nil
        Task {
            defer { sending = false }
            do {
                if decision == "approve" && card.requiresBiometric {
                    try await BiometricGate.authenticate(reason: "Confirm sensitive Obuntu prompt")
                }
                let scopes = card.kind == "access" ? Array(selectedScopes) : nil
                let rem = card.kind == "access" ? (rememberAlways ? "always" : "once") : nil
                try await client.answerCard(card, decision: decision, scopes: scopes, remember: rem)
            } catch {
                feedback = error.localizedDescription
            }
        }
    }
}
