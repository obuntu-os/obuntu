package dev.obuntu.companion.model

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets

/** Parsed QR pairing payload supporting both `obp1://pair?...` and `https://host:port/pair#t=...&k=...`. */
data class QrPairingPayload(
    val baseUrl: String,
    val token: String,
    val identityFingerprint: String,
    val spkiPinB64u: String? = null,
    /** The computer's other addresses (Wi-Fi, Tailscale, ...), from the QR's `h` list: tried when the first one is unreachable. */
    val altBaseUrls: List<String> = emptyList()
) {
    /** Every address to try, the QR's own first. */
    fun allBaseUrls(): List<String> = (listOf(baseUrl) + altBaseUrls).distinct()

    companion object {
        /** `h` = comma-separated host:port list ("192.168.1.5:47800,100.64.0.5:47800,[fd7a::1]:47800"): private addresses only. */
        internal fun parseAlternates(h: String?): List<String> =
            h.orEmpty().split(",").map { it.trim() }.filter { it.isNotEmpty() }.mapNotNull { hp ->
                val url = "https://" + hp.trimEnd('/')
                runCatching { URI(url) }.getOrNull()?.takeIf { it.host != null }?.let { url }
            }.take(6)

        fun parse(raw: String): QrPairingPayload? {
            val trimmed = raw.trim()
            if (trimmed.isEmpty()) return null
            return try {
                val uri = URI(trimmed)
                when (uri.scheme?.lowercase()) {
                    "obp1" -> {
                        val params = parseQuery(uri.rawQuery.orEmpty())
                        val u = params["u"]?.trimEnd('/') ?: return null
                        val t = params["t"] ?: return null
                        val k = params["k"] ?: return null
                        val pin = params["pin"]?.takeIf { it.isNotBlank() }
                        if (!u.startsWith("https://") || t.length < 8 || k.length < 16) return null
                        QrPairingPayload(baseUrl = u, token = t, identityFingerprint = k, spkiPinB64u = pin, altBaseUrls = parseAlternates(params["h"]))
                    }
                    "https" -> {
                        val frag = parseQuery(uri.rawFragment.orEmpty())
                        val t = frag["t"] ?: return null
                        val k = frag["k"] ?: return null
                        val host = uri.host ?: return null
                        val portPart = if (uri.port > 0) ":${uri.port}" else ""
                        val formattedHost = if (host.contains(":") && !host.startsWith("[")) "[$host]" else host
                        QrPairingPayload(
                            baseUrl = "https://$formattedHost$portPart",
                            token = t,
                            identityFingerprint = k,
                            spkiPinB64u = frag["pin"]?.takeIf { it.isNotBlank() },
                            altBaseUrls = parseAlternates(frag["h"])
                        )
                    }
                    else -> null
                }
            } catch (_: Exception) {
                null
            }
        }

        private fun parseQuery(qs: String): Map<String, String> {
            if (qs.isBlank()) return emptyMap()
            return qs.split("&").mapNotNull { part ->
                val idx = part.indexOf('=')
                if (idx <= 0) return@mapNotNull null
                val k = URLDecoder.decode(part.substring(0, idx), StandardCharsets.UTF_8.name())
                val v = URLDecoder.decode(part.substring(idx + 1), StandardCharsets.UTF_8.name())
                k to v
            }.toMap()
        }
    }
}

data class PairedHost(
    val deviceId: String,
    val deviceName: String,
    val baseUrl: String,
    val keyAlias: String,
    val srvPubB64u: String,
    val encPubB64u: String,
    val tlsCertSha256: String = "",
    val tlsSpkiPin: String = "",
    val loginUser: String = "",
    /** The computer's ML-KEM-768 key (signature-checked), empty when it offers only P-256. Once set it may never go away
     *  (a reply without it would be a downgrade). */
    val kemPubB64u: String = "",
    /** The computer's other addresses (Wi-Fi / Tailscale): the app switches to one when [baseUrl] stops answering. */
    val altBaseUrls: List<String> = emptyList()
) {
    val quantumSafe: Boolean get() = kemPubB64u.isNotEmpty()

    /** The same computer reached at its next address (round robin over baseUrl + altBaseUrls). */
    fun nextAddress(): PairedHost? {
        val all = (listOf(baseUrl) + altBaseUrls).distinct()
        if (all.size < 2) return null
        return copy(baseUrl = all[1], altBaseUrls = all.drop(2) + all[0])
    }

    fun toJson(): JSONObject = JSONObject().apply {
        put("deviceId", deviceId)
        put("deviceName", deviceName)
        put("baseUrl", baseUrl)
        put("keyAlias", keyAlias)
        put("srvPubB64u", srvPubB64u)
        put("encPubB64u", encPubB64u)
        put("tlsCertSha256", tlsCertSha256)
        put("tlsSpkiPin", tlsSpkiPin)
        put("loginUser", loginUser)
        put("kemPubB64u", kemPubB64u)
        put("altBaseUrls", JSONArray(altBaseUrls))
    }

    companion object {
        fun fromJson(o: JSONObject): PairedHost = PairedHost(
            deviceId = o.getString("deviceId"),
            deviceName = o.optString("deviceName", "Phone"),
            baseUrl = o.getString("baseUrl"),
            keyAlias = o.getString("keyAlias"),
            srvPubB64u = o.getString("srvPubB64u"),
            encPubB64u = o.getString("encPubB64u"),
            tlsCertSha256 = o.optString("tlsCertSha256", ""),
            tlsSpkiPin = o.optString("tlsSpkiPin", ""),
            loginUser = o.optString("loginUser", ""),
            altBaseUrls = o.optJSONArray("altBaseUrls")?.let { a -> (0 until a.length()).map { a.getString(it) } } ?: emptyList(),
            kemPubB64u = o.optString("kemPubB64u", "")
        )
    }
}

data class CardScope(
    val id: String,
    val label: String,
    val detail: String,
    val checked: Boolean
)

data class CardDetail(
    val label: String,
    val value: String
)

data class CompanionCard(
    val id: String,
    val kind: String,
    val seen: String,
    val summary: String,
    val reason: String = "",
    val agentReason: String = "",
    val client: String = "",
    val deadline: Double = 0.0,
    val label: String = "",
    val secretKind: String = "password",
    val actionId: String = "",
    val program: String = "",
    val account: String = "",
    val notice: String = "",
    val warn: String = "",
    val allowLabel: String = "",
    val denyLabel: String = "",
    val canRemember: Boolean = false,
    val rememberNote: String = "",
    val scopes: List<CardScope> = emptyList(),
    val details: List<CardDetail> = emptyList()
) {
    val isPasswordCard: Boolean
        get() = kind == "system-auth" || kind == "secret" || kind == "password"

    val isOsPrompt: Boolean
        get() = kind == "system-auth" || kind == "usb-auth" || kind == "os-permission"

    val requiresBiometric: Boolean
        get() = kind == "system-auth" || kind == "usb-auth" || kind == "secret" || kind == "password"

    val displayTitle: String
        get() = when (kind) {
            "system-auth" -> "Administrator password needed"
            "usb-auth" -> "New USB device"
            "os-permission" -> "Permission needed"
            "secret", "password" -> "Password needed"
            "access" -> if (client.isNotBlank()) "$client wants access" else "Access request"
            else -> "Please confirm"
        }

    companion object {
        fun fromJson(o: JSONObject): CompanionCard {
            val scopes = mutableListOf<CardScope>()
            val sArr = o.optJSONArray("scopes") ?: JSONArray()
            for (i in 0 until sArr.length()) {
                val s = sArr.optJSONObject(i) ?: continue
                scopes += CardScope(
                    id = s.optString("id"),
                    label = s.optString("label"),
                    detail = s.optString("detail"),
                    checked = s.optBoolean("checked", false)
                )
            }
            val details = mutableListOf<CardDetail>()
            val dArr = o.optJSONArray("details") ?: JSONArray()
            for (i in 0 until dArr.length()) {
                val d = dArr.optJSONObject(i) ?: continue
                details += CardDetail(label = d.optString("label"), value = d.optString("value"))
            }
            return CompanionCard(
                id = o.optString("id"),
                kind = o.optString("kind", "plain"),
                seen = o.optString("seen"),
                summary = o.optString("summary"),
                reason = o.optString("reason"),
                agentReason = o.optString("agent_reason"),
                client = o.optString("client"),
                deadline = o.optDouble("deadline", 0.0),
                label = o.optString("label"),
                secretKind = o.optString("secret_kind", "password"),
                actionId = o.optString("action_id"),
                program = o.optString("program"),
                account = o.optString("account"),
                notice = o.optString("notice"),
                warn = o.optString("warn"),
                allowLabel = o.optString("allow_label"),
                denyLabel = o.optString("deny_label"),
                canRemember = o.optBoolean("can_remember", false),
                rememberNote = o.optString("remember_note"),
                scopes = scopes,
                details = details
            )
        }
    }
}

data class DesktopNotification(
    val id: Int,
    val app: String,
    val title: String,
    val body: String,
    val urgency: Int,
    val onScreen: Boolean
) {
    companion object {
        fun fromJson(o: JSONObject): DesktopNotification = DesktopNotification(
            id = o.optInt("id"),
            app = o.optString("app"),
            title = o.optString("title"),
            body = o.optString("body"),
            urgency = o.optInt("urgency", 1),
            onScreen = o.optBoolean("on_screen", false)
        )

        private val SECURITY_WORDS = Regex(
            "malware|virus|threat|quarantin|rootkit|security|vulnerab|exploit|attack|intrusion|breach|firewall|" +
                "unauthori[sz]ed|failed login|failed sign|suspicious|ransom|phishing",
            RegexOption.IGNORE_CASE
        )
    }

    /** Security alerts (malware found, failed security checks, critical notifications) also ring on the phone. */
    val isSecurity: Boolean
        get() = urgency >= 2 || SECURITY_WORDS.containsMatchIn("$app $title $body")
}

data class NativeInfo(
    val protocolVersion: Int,
    val deviceId: String,
    val deviceName: String,
    val identityFingerprint: String,
    val tlsCertSha256: String,
    val tlsSpkiSha256: String,
    val tlsSpkiPin: String,
    val supportedCardKinds: List<String>,
    val ssePath: String,
    val polkitEnabled: Boolean,
    val polkitAllowed: Boolean,
    val screenLocked: Boolean,
    val allowWhileLocked: Boolean,
    val promptsActive: Boolean,
    val promptsReason: String,
    /** The computer offers the security report and Ask AI (older ones do not). */
    val hasSecurity: Boolean = false,
    /** The computer's own name. */
    val computer: String = "",
    /** Seeing its screen from this phone: "off", "watch", "control", or "" when it can't do that yet. */
    val view: String = "",
    /** This phone may ask for it, and how that stands: "waiting" (a card is up on the computer), "refused" or "". */
    val canAskView: Boolean = false,
    val viewAsk: String = ""
) {
    companion object {
        fun fromJson(o: JSONObject): NativeInfo {
            val kinds = mutableListOf<String>()
            val kArr = o.optJSONArray("supported_card_kinds") ?: JSONArray()
            for (i in 0 until kArr.length()) kinds += kArr.optString(i)
            return NativeInfo(
                protocolVersion = o.optInt("protocol_version", 1),
                deviceId = o.optString("device_id"),
                deviceName = o.optString("device_name"),
                identityFingerprint = o.optString("identity_fingerprint"),
                tlsCertSha256 = o.optString("tls_cert_sha256"),
                tlsSpkiSha256 = o.optString("tls_spki_sha256"),
                tlsSpkiPin = o.optString("tls_spki_pin"),
                supportedCardKinds = kinds,
                ssePath = o.optString("sse_path", "/api/events"),
                polkitEnabled = o.optBoolean("polkit_enabled", false),
                polkitAllowed = o.optBoolean("polkit_allowed", false),
                screenLocked = o.optBoolean("screen_locked", false),
                allowWhileLocked = o.optBoolean("allow_while_locked", true),
                promptsActive = o.optBoolean("prompts_active", false),
                promptsReason = o.optString("prompts_reason"),
                hasSecurity = o.optString("security_path").isNotEmpty(),
                computer = o.optString("computer"),
                view = o.optString("view"),
                canAskView = o.optString("view_ask_path").isNotEmpty(),
                viewAsk = o.optString("view_ask")
            )
        }
    }
}

sealed class SseEvent {
    data class Hello(val device: String, val name: String, val polkit: Boolean, val locked: Boolean) : SseEvent()
    data class Card(val card: CompanionCard) : SseEvent()
    data class Cleared(val id: String, val reason: String) : SseEvent()
    data class Notification(val items: List<DesktopNotification>) : SseEvent()
    data class Ping(val ts: Double) : SseEvent()
    /** A fix or an AI answer moved on. */
    data class Insight(val answers: List<AskAnswer>) : SseEvent()
}

enum class ConnectionStatus {
    DISCONNECTED,
    CONNECTING,
    CONNECTED,
    UNPAIRED,
    ERROR
}
