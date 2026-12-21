import SwiftUI

/// Paired computers, TLS pin inspection, capability state from `/api/native-info`,
/// and AirPlay Mirroring quick-guide.
struct SettingsView: View {
    @ObservedObject var client: CompanionClient
    let onPairAnother: () -> Void

    var body: some View {
        List {
            Section("Paired Computers") {
                ForEach(client.hosts) { host in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(host.deviceName)
                                .font(.headline)
                            if host.deviceId == client.activeHost?.deviceId {
                                Text("Active")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(.teal)
                            }
                            Spacer()
                        }
                        Text(host.baseUrl)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        if !host.tlsSpkiPin.isEmpty {
                            Text("TLS Pin: \(host.tlsSpkiPin.prefix(34))...")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                        }
                        HStack {
                            if host.deviceId != client.activeHost?.deviceId {
                                Button("Connect") { client.selectHost(host) }
                                    .buttonStyle(.bordered)
                            } else {
                                Button("Reconnect SSE") { client.startEventStream() }
                                    .buttonStyle(.bordered)
                            }
                            Button("Unpair", role: .destructive) {
                                Task { await client.unpair(host) }
                            }
                            .buttonStyle(.bordered)
                        }
                    }
                    .padding(.vertical, 4)
                }

                Button("Pair Another Computer") {
                    onPairAnother()
                }
            }

            if let info = client.nativeInfo {
                Section("Capabilities (/api/native-info)") {
                    LabeledContent("Root & polkit prompts", value: info.polkitEnabled ? "Enabled" : "Off")
                    LabeledContent("Allow while locked", value: info.allowWhileLocked ? "On" : "Off")
                    LabeledContent("Laptop screen", value: info.screenLocked ? "Locked" : "Unlocked")
                    LabeledContent("Event stream", value: info.ssePath)
                    LabeledContent("Card kinds", value: info.supportedCardKinds.joined(separator: ", "))
                }
            }

            Section("AirPlay Mirroring Quick-Guide") {
                Text("To mirror your iPhone or iPad screen onto your Obuntu desktop over LAN:")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                Text("1. Ensure both iPhone and Obuntu are on the same local Wi-Fi.\n2. Start UxPlay / AirPlay receiver in Obuntu Connect settings.\n3. Open Control Center on iPhone → Screen Mirroring → select your Obuntu host.")
                    .font(.caption)
            }
        }
        .navigationTitle("Devices & Settings")
    }
}
