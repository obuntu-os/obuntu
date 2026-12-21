import SwiftUI

struct ContentView: View {
    @ObservedObject var client: CompanionClient
    @Binding var pendingPairingUri: String
    @Binding var showPairingSheet: Bool

    var body: some View {
        Group {
            if client.activeHost == nil {
                NavigationStack {
                    PairingView(
                        client: client,
                        initialUri: pendingPairingUri,
                        onDone: {
                            pendingPairingUri = ""
                            showPairingSheet = false
                        }
                    )
                }
            } else {
                TabView {
                    NavigationStack {
                        PromptsView(client: client)
                    }
                    .tabItem {
                        Label("Prompts", systemImage: "shield.lefthalf.filled")
                    }
                    .badge(client.activeCard != nil ? 1 : 0)

                    NavigationStack {
                        NotificationsView(client: client)
                    }
                    .tabItem {
                        Label("Alerts", systemImage: "bell.fill")
                    }

                    NavigationStack {
                        SettingsView(client: client, onPairAnother: { showPairingSheet = true })
                    }
                    .tabItem {
                        Label("Devices", systemImage: "laptopcomputer")
                    }
                }
                .sheet(isPresented: $showPairingSheet) {
                    NavigationStack {
                        PairingView(
                            client: client,
                            initialUri: pendingPairingUri,
                            onDone: {
                                pendingPairingUri = ""
                                showPairingSheet = false
                            }
                        )
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button("Cancel") { showPairingSheet = false }
                            }
                        }
                    }
                }
            }
        }
        .tint(Color(red: 0.37, green: 0.92, blue: 0.83))
    }
}
