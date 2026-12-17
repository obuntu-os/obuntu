import SwiftUI

/// QR + 2FA computer login password pairing screen.
/// Supports both `obp1://pair?...` and `https://host:port/pair#t=...&k=...` QR codes with direct TLS pinning.
struct PairingView: View {
    @ObservedObject var client: CompanionClient
    let initialUri: String
    let onDone: () -> Void

    @State private var qrText: String = ""
    @State private var parsedQr: QrPairingPayload?
    @State private var verifiedUser: String?
    @State private var deviceName: String = "iPhone"
    @State private var loginPassword: String = ""
    @State private var busy: Bool = false
    @State private var errorMessage: String?

    var body: some View {
        Form {
            Section("Scan or Paste Pairing QR") {
                Text("On Obuntu, open Super+Space → Connect → Phone companion → Pair a phone, then scan the QR code or open the obp1:// link.")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                TextField("obp1://pair?... or https://.../pair#...", text: $qrText)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .onChange(of: qrText) { newValue in
                        verifyQr(newValue)
                    }
            }

            if let qr = parsedQr {
                Section("Verified Computer") {
                    LabeledContent("Host", value: qr.baseUrl)
                    LabeledContent("Key Pin", value: qr.identityFingerprint)
                    if let user = verifiedUser {
                        LabeledContent("Account", value: user)
                    }
                }

                Section("Two-Factor Pairing") {
                    TextField("Phone Name", text: $deviceName)
                    SecureField("Computer Login Password", text: $loginPassword)
                        .textContentType(.password)
                    Text("Encrypted end-to-end with ECDH P-256 + AES-256-GCM for your computer only. Direct TLS pinning is used — no .mobileconfig CA profile is needed.")
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    Button {
                        performPair(qr: qr)
                    } label: {
                        HStack {
                            Spacer()
                            if busy {
                                ProgressView()
                            } else {
                                Text("Pair & Pin Certificate").fontWeight(.semibold)
                            }
                            Spacer()
                        }
                    }
                    .disabled(busy || verifiedUser == nil || loginPassword.isEmpty)
                }
            }

            if let errorMessage {
                Section {
                    Text(errorMessage)
                        .foregroundStyle(.red)
                }
            }
        }
        .navigationTitle("Pair with Obuntu")
        .onAppear {
            if !initialUri.isEmpty && qrText.isEmpty {
                qrText = initialUri
                verifyQr(initialUri)
            }
        }
    }

    private func verifyQr(_ raw: String) {
        parsedQr = QrPairingPayload.parse(raw)
        verifiedUser = nil
        errorMessage = nil
        guard let qr = parsedQr else { return }
        busy = true
        Task {
            do {
                let pk = try await client.fetchPairKey(qr: qr)
                verifiedUser = pk.user.isEmpty ? "your computer account" : pk.user
            } catch {
                errorMessage = error.localizedDescription
            }
            busy = false
        }
    }

    private func performPair(qr: QrPairingPayload) {
        let pw = loginPassword
        loginPassword = ""
        errorMessage = nil
        busy = true
        Task {
            do {
                _ = try await client.pair(qr: qr, deviceName: deviceName, loginPassword: pw)
                onDone()
            } catch {
                errorMessage = error.localizedDescription
            }
            busy = false
        }
    }
}
