package dev.obuntu.companion.security

import android.content.Context
import androidx.security.crypto.EncryptedSharedPreferences
import androidx.security.crypto.MasterKey
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.AskAnswer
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
class DeviceStore(private val appContext: Context) {
    private val prefs by lazy {
        val masterKey = MasterKey.Builder(appContext.applicationContext)
            .setKeyScheme(MasterKey.KeyScheme.AES256_GCM)
            .build()
        EncryptedSharedPreferences.create(
            appContext.applicationContext,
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

    /** Alerts the person deleted or archived on this phone (survive restarts). */
    fun saveCleared(state: CompanionStateHolder.Cleared) {
        prefs.edit()
            .putInt("alerts_cleared_up_to", state.upTo)
            .putString("alerts_dismissed", state.deleted.joinToString(","))
            .putString("alerts_archived", state.archived.joinToString(","))
            .apply()
    }

    fun loadCleared(): CompanionStateHolder.Cleared {
        fun ids(key: String) = (prefs.getString(key, "") ?: "").split(",").mapNotNull { it.toIntOrNull() }.toSet()
        return CompanionStateHolder.Cleared(prefs.getInt("alerts_cleared_up_to", 0), ids("alerts_dismissed"), ids("alerts_archived"))
    }

    fun setActiveHost(deviceId: String) {
        prefs.edit().putString(KEY_ACTIVE_ID, deviceId).apply()
    }

    fun removeHost(deviceId: String) {
        val current = listHosts()
        val removed = current.firstOrNull { it.deviceId == deviceId }
        removed?.let { ObuntuCrypto.deleteKeystoreKey(it.keyAlias) }
        PasswordVault.forget(appContext, deviceId)         // a password kept for fingerprint approval goes with the pairing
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

    /** This phone's questions to the AI, newest first, and a count that goes up when a fix or an answer moved on. */
    private val _answers = MutableStateFlow<List<AskAnswer>>(emptyList())
    val answers: StateFlow<List<AskAnswer>> = _answers.asStateFlow()
    private val _insightTick = MutableStateFlow(0)
    val insightTick: StateFlow<Int> = _insightTick.asStateFlow()

    fun setAnswers(list: List<AskAnswer>) {
        _answers.value = list
        _insightTick.value += 1
    }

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

    /** What the person tidied away on this phone: everything up to a watermark id ("Clear all"), single deleted ids,
     *  and archived ids (kept, out of the way, until deleted). Phone-only: the computer's own list is not changed. */
    data class Cleared(val upTo: Int = 0, val deleted: Set<Int> = emptySet(), val archived: Set<Int> = emptySet())

    @Volatile private var cleared = Cleared()
    /** The state before the last delete / archive / clear, for Undo (one step). */
    @Volatile private var beforeLast: Cleared? = null
    private var allNotifications: List<DesktopNotification> = emptyList()

    private val _archived = MutableStateFlow<List<DesktopNotification>>(emptyList())
    val archived: StateFlow<List<DesktopNotification>> = _archived.asStateFlow()

    private fun publish() {
        val c = cleared
        val kept = allNotifications.filter { it.id !in c.deleted }
        _notifications.value = kept.filter { it.id > c.upTo && it.id !in c.archived }
        _archived.value = kept.filter { it.id in c.archived }
    }

    private fun change(next: Cleared) {
        beforeLast = cleared
        cleared = next
        publish()
    }

    fun setNotifications(items: List<DesktopNotification>) {
        allNotifications = items
        publish()
    }

    /** Clears every alert shown now (archived ones stay archived). */
    fun clearAll() = change(cleared.copy(upTo = maxOf(cleared.upTo, allNotifications.maxOfOrNull { it.id } ?: 0)))

    fun delete(id: Int) = change(cleared.copy(deleted = cleared.deleted + id, archived = cleared.archived - id))

    fun archive(id: Int) = change(cleared.copy(archived = cleared.archived + id))

    fun unarchive(id: Int) = change(cleared.copy(archived = cleared.archived - id))

    fun deleteAllArchived() = change(cleared.copy(deleted = cleared.deleted + cleared.archived, archived = emptySet()))

    /** Puts back what the last delete / archive / clear changed. False when there is nothing to undo. */
    fun undo(): Boolean {
        val prev = beforeLast ?: return false
        beforeLast = null
        cleared = prev
        publish()
        return true
    }

    fun restoreCleared(state: Cleared) {
        cleared = state
        beforeLast = null
        publish()
    }

    fun clearedState(): Cleared = cleared

    fun setNativeInfo(info: NativeInfo?) {
        _nativeInfo.value = info
    }
}
