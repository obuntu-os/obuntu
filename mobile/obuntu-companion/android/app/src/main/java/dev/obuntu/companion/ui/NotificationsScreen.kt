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
import androidx.compose.ui.Alignment
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.Icons
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.TextButton
import androidx.compose.foundation.layout.Row
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.DesktopNotification

/** Alerts from the computer (redacted). Clear them all or one by one (on this phone only); security alerts stand out. */
@Composable
fun NotificationsScreen(
    items: List<DesktopNotification>,
    onClearAll: () -> Unit = {},
    onDismiss: (Int) -> Unit = {}
) {
    Column(modifier = Modifier.fillMaxSize()) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 12.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            Text("Alerts", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
            if (items.isNotEmpty()) {
                TextButton(onClick = onClearAll) { Text("Clear all") }
            }
        }
        if (items.isEmpty()) {
            Column(
                modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Text("You're all caught up", style = MaterialTheme.typography.titleMedium)
                Text(
                    "Your computer's alerts show here. Security alerts, like malware found, also ring this phone.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = ObuntuMuted
                )
            }
            return@Column
        }
        LazyColumn(
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            items(items, key = { it.id }) { note ->
                val security = note.isSecurity
                Card(
                    modifier = Modifier.fillMaxWidth(),
                    colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
                    border = BorderStroke(if (security) 1.5.dp else 1.dp, if (security) ObuntuDanger else ObuntuBorder)
                ) {
                    Row(modifier = Modifier.padding(start = 14.dp, top = 10.dp, bottom = 12.dp), verticalAlignment = Alignment.Top) {
                        Column(modifier = Modifier.weight(1f).padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                (if (security) "Security · " else "") + note.app.ifBlank { "Obuntu" },
                                style = MaterialTheme.typography.labelMedium,
                                color = if (security) ObuntuDanger else ObuntuAccent
                            )
                            Text(
                                note.title.ifBlank { note.app },
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold
                            )
                            if (note.body.isNotBlank()) {
                                Text(note.body, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted)
                            }
                        }
                        IconButton(onClick = { onDismiss(note.id) }) {
                            Icon(Icons.Default.Close, contentDescription = "Clear this alert", tint = ObuntuMuted)
                        }
                    }
                }
            }
        }
    }
}
