package dev.obuntu.companion.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.DesktopNotification

/** Redacted desktop notifications mirrored in real time over GET /api/events. */
@Composable
fun NotificationsScreen(items: List<DesktopNotification>) {
    if (items.isEmpty()) {
        Column(
            modifier = Modifier.fillMaxSize().padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text("Desktop Notifications", style = MaterialTheme.typography.titleLarge)
            Text(
                "No notifications yet. Redacted desktop notifications arrive automatically over the encrypted event stream.",
                style = MaterialTheme.typography.bodyMedium,
                color = ObuntuMuted
            )
        }
        return
    }

    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        items(items, key = { it.id }) { note ->
            Card(
                modifier = Modifier.fillMaxWidth(),
                colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                border = BorderStroke(1.dp, if (note.urgency >= 2) ObuntuWarn else ObuntuBorder)
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    if (note.app.isNotBlank()) {
                        Text(note.app, style = MaterialTheme.typography.labelSmall, color = ObuntuAccent)
                    }
                    Text(
                        note.title.ifBlank { note.app },
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.SemiBold
                    )
                    if (note.body.isNotBlank()) {
                        Text(note.body, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                    }
                }
            }
        }
    }
}
