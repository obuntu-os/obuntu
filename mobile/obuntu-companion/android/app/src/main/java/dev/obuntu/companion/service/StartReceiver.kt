package dev.obuntu.companion.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import dev.obuntu.companion.security.DeviceStore

/** Reconnects to the paired computer after the phone restarts or the app updates. Does nothing when none is paired. */
class StartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (runCatching { DeviceStore(context).activeHost() }.getOrNull() != null) CompanionEventService.start(context)
    }
}
