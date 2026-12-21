package dev.obuntu.companion.security

import android.content.Context
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.CompanionCard
import dev.obuntu.companion.model.ConnectionStatus
import dev.obuntu.companion.model.DesktopNotification
import dev.obuntu.companion.model.NativeInfo
import dev.obuntu.companion.model.PairedHost
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray

/** Encrypted local store for paired Obuntu host metadata and TLS pins (keys remain inside AndroidKeyStore). */
class DeviceStore(context: Context) {
    private val prefs by lazy {
        val masterKey = MasterKey.Builder(context.applicationContext)
            .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
            .build()
        EncryptedSharedPreferences.create(
            context.applicationContext,
            "obuntu_companion_hosts",
            masterKey,
            EncryptedSharedPreferences.PrefKeyEncryptionScheme.AES256_SIV,
            EncryptedSharedPreferences.PrefValueEncryptionScheme.AES256_GCM
        )
    }

    fun listHosts(): List<PairedHost> {
        val raw = prefs.getString(KEY_HOSTS, "[]") ?: "[]"
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return emptyList()
        val out = mutableListOf<PairedHost>()
        for (i in 0 until arr.length()) {
            arr.optJSONObject(i)?.let { runCatching { PairedHost.fromJson(it) }.getOrNull()?.let(out::add) }
        }
        return out
    }

    fun activeHost(): PairedHost? {
        val hosts = listHosts()
        val activeId = prefs.getString(KEY_ACTIVE_ID, null)
        return hosts.firstOrNull { it.deviceId == activeId } ?: hosts.firstOrNull()
    }

    fun saveHost(host: PairedHost, setActive: Boolean = true) {
        val existing = listHosts().filterNot { it.deviceId == host.deviceId } + host
        val arr = JSONArray()
        existing.forEach { arr.put(it.toJson()) }
        prefs.edit().apply {
            putString(KEY_HOSTS, arr.toString())
            if (setActive) putString(KEY_ACTIVE_ID, host.deviceId)
        }.apply()
    }

    /** Alerts the person cleared on this phone (survive restarts). */
    fun saveCleared(upTo: Int, ids: Set<Int>) {
        prefs.edit().putInt("alerts_cleared_up_to", upTo).putString("alerts_dismissed", ids.joinToString(",")).apply()
    }

    fun loadCleared(): Pair<Int, Set<Int>> =
        prefs.getInt("alerts_cleared_up_to", 0) to
            (prefs.getString("alerts_dismissed", "") ?: "").split(",").mapNotNull { it.toIntOrNull() }.toSet()

    fun setActiveHost(deviceId: String) {
        prefs.edit().putString(KEY_ACTIVE_ID, deviceId).apply()
    }

    fun removeHost(deviceId: String) {
        val current = listHosts()
        val removed = current.firstOrNull { it.deviceId == deviceId }
        removed?.let { ObuntuCrypto.deleteKeystoreKey(it.keyAlias) }
        val kept = current.filterNot { it.deviceId == deviceId }
        val arr = JSONArray()
        kept.forEach { arr.put(it.toJson()) }
        prefs.edit().apply {
            putString(KEY_HOSTS, arr.toString())
            if (prefs.getString(KEY_ACTIVE_ID, null) == deviceId) {
                putString(KEY_ACTIVE_ID, kept.firstOrNull()?.deviceId)
            }
        }.apply()
    }

    companion object {
        private const val KEY_HOSTS = "hosts_json"
        private const val KEY_ACTIVE_ID = "active_device_id"
    }
}

/** Shared reactive state updated by [dev.obuntu.companion.service.CompanionEventService] and observed by Compose UI. */
object CompanionStateHolder {
    private val _status = MutableStateFlow(ConnectionStatus.DISCONNECTED)
    val status: StateFlow<ConnectionStatus> = _status.asStateFlow()

    private val _statusDetail = MutableStateFlow("Not connected")
    val statusDetail: StateFlow<String> = _statusDetail.asStateFlow()

    private val _activeCard = MutableStateFlow<CompanionCard?>(null)
    val activeCard: StateFlow<CompanionCard?> = _activeCard.asStateFlow()

    private val _notifications = MutableStateFlow<List<DesktopNotification>>(emptyList())
    val notifications: StateFlow<List<DesktopNotification>> = _notifications.asStateFlow()

    private val _nativeInfo = MutableStateFlow<NativeInfo?>(null)
    val nativeInfo: StateFlow<NativeInfo?> = _nativeInfo.asStateFlow()

    fun setStatus(s: ConnectionStatus, detail: String) {
        _status.value = s
        _statusDetail.value = detail
    }

    fun setCard(card: CompanionCard?) {
        _activeCard.value = card
    }

    fun clearCardIfMatches(id: String) {
        if (_activeCard.value?.id == id || id.isBlank()) {
            _activeCard.value = null
        }
    }

    // Alerts cleared on this phone: everything up to a watermark id ("Clear all") plus single dismissed ids.
    // Phone-only: the computer's own list is not changed.
    @Volatile private var clearedUpTo = 0
    private val dismissed = mutableSetOf<Int>()
    private var allNotifications: List<DesktopNotification> = emptyList()

    private fun publish() {
        _notifications.value = allNotifications.filter { it.id > clearedUpTo && it.id !in dismissed }
    }

    fun setNotifications(items: List<DesktopNotification>) {
        allNotifications = items
        publish()
    }

    fun clearAll(): Int {
        clearedUpTo = maxOf(clearedUpTo, allNotifications.maxOfOrNull { it.id } ?: 0)
        dismissed.clear()
        publish()
        return clearedUpTo
    }

    fun dismiss(id: Int) {
        dismissed.add(id)
        publish()
    }

    fun restoreCleared(upTo: Int, ids: Set<Int>) {
        clearedUpTo = upTo
        dismissed.clear(); dismissed.addAll(ids)
        publish()
    }

    fun clearedState(): Pair<Int, Set<Int>> = clearedUpTo to dismissed.toSet()

    fun setNativeInfo(info: NativeInfo?) {
        _nativeInfo.value = info
    }
}
