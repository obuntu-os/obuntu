import SwiftUI

/// Live redacted desktop notifications pushed from `GET /api/events`.
struct NotificationsView: View {
    @ObservedObject var client: CompanionClient

    var body: some View {
        List {
            if client.notifications.isEmpty {
                Text("No desktop notifications yet. Redacted alerts from your Obuntu computer appear here automatically.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(client.notifications) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        if !item.app.isEmpty {
                            Text(item.app)
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.teal)
                        }
                        Text(item.title.isEmpty ? item.app : item.title)
                            .font(.headline)
                        if !item.body.isEmpty {
                            Text(item.body)
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }
        }
        .navigationTitle("Notifications")
        .refreshable {
            await client.refreshNow()
        }
    }
}
