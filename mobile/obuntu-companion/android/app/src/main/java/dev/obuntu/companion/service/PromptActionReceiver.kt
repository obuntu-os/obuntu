package dev.obuntu.companion.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationManagerCompat
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.CompanionCard
import dev.obuntu.companion.net.CompanionApi
import dev.obuntu.companion.security.CompanionStateHolder
import dev.obuntu.companion.security.DeviceStore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch

/** Handles inline Approve / Deny / Cancel taps from the `obuntu_prompts` notification channel. */
class PromptActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == ACTION_CLEAR_ALERT) {
            // "Clear" on an alert's notification: gone from the shade and from the app's list, also after a restart
            val id = intent.getIntExtra(CompanionEventService.EXTRA_SHOW_ALERT, -1)
            if (id < 0) return
            val store = DeviceStore(context)
            CompanionStateHolder.restoreCleared(store.loadCleared())
            CompanionStateHolder.delete(id)
            store.saveCleared(CompanionStateHolder.clearedState())
            CompanionEventService.cancelAlerts(context, listOf(id))
            return
        }
        if (intent.action != ACTION_ANSWER_CARD) return
        val deviceId = intent.getStringExtra(EXTRA_DEVICE_ID) ?: return
        val cardId = intent.getStringExtra(EXTRA_CARD_ID) ?: return
        val seen = intent.getStringExtra(EXTRA_CARD_SEEN) ?: return
        val kind = intent.getStringExtra(EXTRA_CARD_KIND) ?: "plain"
        val decision = intent.getStringExtra(EXTRA_DECISION) ?: return

        val pending = goAsync()
        CoroutineScope(Dispatchers.IO).launch {
            try {
                val store = DeviceStore(context)
                val host = store.listHosts().firstOrNull { it.deviceId == deviceId } ?: return@launch
                val kp = ObuntuCrypto.generateOrLoadKeystoreKey(host.keyAlias)
                val api = CompanionApi(host, kp)
                val stub = CompanionCard(id = cardId, kind = kind, seen = seen, summary = "")
                api.answerCard(stub, decision)
                CompanionStateHolder.clearCardIfMatches(cardId)
                NotificationManagerCompat.from(context).cancel(CompanionEventService.NOTIF_ID_PROMPT)
            } catch (_: Exception) {
                // Keep UI state synced via the SSE stream if the request failed or already resolved.
            } finally {
                pending.finish()
            }
        }
    }

    companion object {
        const val ACTION_CLEAR_ALERT = "dev.obuntu.companion.action.CLEAR_ALERT"
        const val ACTION_ANSWER_CARD = "dev.obuntu.companion.action.ANSWER_CARD"
        const val EXTRA_DEVICE_ID = "device_id"
        const val EXTRA_CARD_ID = "card_id"
        const val EXTRA_CARD_SEEN = "card_seen"
        const val EXTRA_CARD_KIND = "card_kind"
        const val EXTRA_DECISION = "decision"
    }
}
