package dev.obuntu.companion.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Archive
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Unarchive
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.obuntu.companion.model.DesktopNotification
import kotlinx.coroutines.launch

/**
 * Alerts from the computer (redacted), tidied with a swipe: left deletes, right archives (kept out of the way under
 * "Archived"). Every change can be undone from the bar at the bottom, and TalkBack offers the same as actions.
 * Phone-only: the computer's own list is not changed. Security alerts stand out.
 */
@Composable
fun NotificationsScreen(
    items: List<DesktopNotification>,
    archived: List<DesktopNotification> = emptyList(),
    onClearAll: () -> Unit = {},
    onDelete: (Int) -> Unit = {},
    onArchive: (Int) -> Unit = {},
    onUnarchive: (Int) -> Unit = {},
    onDeleteArchived: () -> Unit = {},
    onUndo: () -> Unit = {},
    /** Null when the computer has no Ask AI for phones yet. */
    onAsk: ((DesktopNotification) -> Unit)? = null,
    /** The alert opened from a notification: shown open. */
    openId: Int = -1
) {
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    var showArchived by rememberSaveable { mutableStateOf(false) }

    fun offerUndo(message: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            val r = snackbar.showSnackbar(message, actionLabel = "Undo", withDismissAction = true, duration = SnackbarDuration.Short)
            if (r == SnackbarResult.ActionPerformed) onUndo()
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        Column(modifier = Modifier.fillMaxSize()) {
            Row(
                modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 12.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(if (showArchived) "Archived" else "Alerts", style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                when {
                    showArchived -> TextButton(onClick = { showArchived = false }) { Text("Back to alerts") }
                    items.isNotEmpty() -> TextButton(onClick = {
                        val n = items.size
                        onClearAll()
                        offerUndo(if (n == 1) "1 alert cleared" else "$n alerts cleared")
                    }) { Text("Clear all") }
                }
            }
            val list = if (showArchived) archived else items
            if (list.isEmpty()) {
                Column(
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(if (showArchived) "Nothing archived" else "You're all caught up", style = MaterialTheme.typography.titleMedium)
                    Text(
                        if (showArchived) "Swipe an alert to the right to keep it here, out of the way."
                        else "Your computer's alerts show here. Security alerts, like malware found, also ring this phone.",
                        style = MaterialTheme.typography.bodyMedium,
                        color = ObuntuMuted
                    )
                }
            } else {
                Text(
                    if (showArchived) "Swipe left to delete, right to put back." else "Swipe left to delete, right to archive.",
                    style = MaterialTheme.typography.bodySmall,
                    color = ObuntuMuted,
                    modifier = Modifier.padding(start = 16.dp, top = 2.dp)
                )
            }
            LazyColumn(
                modifier = Modifier.weight(1f).fillMaxWidth(),
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 88.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                items(list, key = { it.id }) { note ->
                    SwipeAlert(
                        note = note,
                        archived = showArchived,
                        startOpen = note.id == openId,
                        onAsk = onAsk,
                        onDelete = { onDelete(note.id); offerUndo("Alert deleted") },
                        onSecondary = {
                            if (showArchived) { onUnarchive(note.id); offerUndo("Put back in alerts") }
                            else { onArchive(note.id); offerUndo("Alert archived") }
                        }
                    )
                }
                if (!showArchived && archived.isNotEmpty()) {
                    item(key = "archived-link") {
                        TextButton(onClick = { showArchived = true }, modifier = Modifier.fillMaxWidth()) {
                            Icon(Icons.Outlined.Archive, contentDescription = null)
                            Spacer(Modifier.width(8.dp))
                            Text("Archived (${archived.size})")
                        }
                    }
                }
                if (showArchived && archived.isNotEmpty()) {
                    item(key = "delete-archived") {
                        TextButton(onClick = {
                            val n = archived.size
                            onDeleteArchived()
                            offerUndo(if (n == 1) "1 archived alert deleted" else "$n archived alerts deleted")
                        }, modifier = Modifier.fillMaxWidth()) {
                            Text("Delete all archived", color = ObuntuDanger)
                        }
                    }
                }
            }
        }
        SnackbarHost(snackbar, modifier = Modifier.align(Alignment.BottomCenter).padding(12.dp))
    }
}

/** One alert: swipe left = delete (red), swipe right = archive or put back (accent). A light tick when it lets go. */
@Composable
private fun SwipeAlert(note: DesktopNotification, archived: Boolean, startOpen: Boolean, onAsk: ((DesktopNotification) -> Unit)?, onDelete: () -> Unit, onSecondary: () -> Unit) {
    val haptic = LocalHapticFeedback.current
    val state = rememberSwipeToDismissBoxState(
        confirmValueChange = { v ->
            when (v) {
                SwipeToDismissBoxValue.EndToStart -> { haptic.performHapticFeedback(HapticFeedbackType.LongPress); onDelete(); true }
                SwipeToDismissBoxValue.StartToEnd -> { haptic.performHapticFeedback(HapticFeedbackType.LongPress); onSecondary(); true }
                SwipeToDismissBoxValue.Settled -> false
            }
        },
        positionalThreshold = { total -> total * 0.35f }
    )
    val secondaryLabel = if (archived) "Put back" else "Archive"
    SwipeToDismissBox(
        state = state,
        modifier = Modifier.semantics {
            customActions = listOf(
                CustomAccessibilityAction("Delete") { onDelete(); true },
                CustomAccessibilityAction(secondaryLabel) { onSecondary(); true }
            )
        },
        backgroundContent = {
            val dir = state.dismissDirection
            val color by animateColorAsState(
                when (dir) {
                    SwipeToDismissBoxValue.EndToStart -> ObuntuDanger
                    SwipeToDismissBoxValue.StartToEnd -> ObuntuAccent
                    else -> Color.Transparent
                },
                label = "swipe"
            )
            Row(
                modifier = Modifier.fillMaxSize().background(color, RoundedCornerShape(12.dp)).padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = if (dir == SwipeToDismissBoxValue.EndToStart) Arrangement.End else Arrangement.Start
            ) {
                if (dir == SwipeToDismissBoxValue.StartToEnd) {
                    Icon(if (archived) Icons.Outlined.Unarchive else Icons.Outlined.Archive, contentDescription = null, tint = ObuntuBg)
                    Spacer(Modifier.width(8.dp))
                    Text(secondaryLabel, color = ObuntuBg, fontWeight = FontWeight.SemiBold)
                } else if (dir == SwipeToDismissBoxValue.EndToStart) {
                    Text("Delete", color = Color.White, fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.width(8.dp))
                    Icon(Icons.Outlined.Delete, contentDescription = null, tint = Color.White)
                }
            }
        }
    ) {
        AlertCard(note, startOpen, onAsk, onDelete)
    }
}

@Composable
private fun AlertCard(note: DesktopNotification, startOpen: Boolean, onAsk: ((DesktopNotification) -> Unit)?, onDelete: () -> Unit) {
    val security = note.isSecurity
    var open by rememberSaveable(note.id, startOpen) { mutableStateOf(startOpen) }
    Card(
        onClick = { open = !open },
        modifier = Modifier.fillMaxWidth(),
        shape = RoundedCornerShape(12.dp),
        colors = CardDefaults.cardColors(containerColor = ObuntuSurface, contentColor = ObuntuText),
        border = BorderStroke(if (security) 1.5.dp else 1.dp, if (security) ObuntuDanger else ObuntuBorder)
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(
                (if (security) "Security · " else "") + note.app.ifBlank { "Obuntu" },
                style = MaterialTheme.typography.labelMedium,
                color = if (security) ObuntuDanger else ObuntuAccent
            )
            Text(note.title.ifBlank { note.app }, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
            if (note.body.isNotBlank()) {
                Text(note.body, style = MaterialTheme.typography.bodyMedium, color = ObuntuMuted, maxLines = if (open) Int.MAX_VALUE else 2, overflow = TextOverflow.Ellipsis)
            }
            if (open) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 6.dp)) {
                    if (onAsk != null) OutlinedButton(onClick = { onAsk(note) }) { Text("Ask AI") }
                    TextButton(onClick = onDelete) { Text("Clear") }
                }
            }
        }
    }
}
