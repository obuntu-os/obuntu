package dev.obuntu.companion.net

import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.crypto.ViewHandshake
import dev.obuntu.companion.model.AiFix
import dev.obuntu.companion.model.AskAnswer
import dev.obuntu.companion.model.AskPreview
import dev.obuntu.companion.model.CompanionCard
import dev.obuntu.companion.model.DesktopNotification
import dev.obuntu.companion.model.NativeInfo
import dev.obuntu.companion.model.PairedHost
import dev.obuntu.companion.model.QrPairingPayload
import dev.obuntu.companion.model.SecurityReport
import dev.obuntu.companion.model.SseEvent
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import okhttp3.Call
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.Request
import okhttp3.RequestBody
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okio.BufferedSink
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.InetAddress
import java.net.Socket
import java.nio.charset.StandardCharsets
import java.security.KeyPair

class CompanionApiException(val status: Int, message: String, val removed: Boolean = false) : IOException(message)

data class PairKeyResult(
    val user: String,
    val srvPubRaw: ByteArray,
    val encPubRaw: ByteArray,
    val kemPubRaw: ByteArray? = null,
    /** The address that answered (the QR's first, or one of its alternates) */
    val baseUrl: String = ""
)

/** The computer's ML-KEM-768 key from a reply, only when its identity key signed it; null when none is offered. */
internal fun trustedKem(srvPubRaw: ByteArray, j: JSONObject): ByteArray? {
    val kem = j.optString("kem_pub", "")
    if (kem.isEmpty()) return null
    val raw = ObuntuCrypto.unb64u(kem)
    if (raw.size != ObuntuCrypto.MLKEM768_PUB_LEN ||
        !ObuntuCrypto.verify(srvPubRaw, ObuntuCrypto.kemMessage(raw), ObuntuCrypto.unb64u(j.optString("kem_sig", "")))
    ) {
        throw CompanionApiException(502, "The computer's post-quantum key could not be verified.")
    }
    return raw
}

/** Taps and keys go out at once instead of waiting for the last packet to be confirmed. */
private object NoDelaySockets : javax.net.SocketFactory() {
    private val real = getDefault()
    private fun Socket.now() = apply { tcpNoDelay = true }
    override fun createSocket(): Socket = real.createSocket().now()
    override fun createSocket(h: String, p: Int): Socket = real.createSocket(h, p).now()
    override fun createSocket(h: String, p: Int, l: InetAddress, lp: Int): Socket = real.createSocket(h, p, l, lp).now()
    override fun createSocket(h: InetAddress, p: Int): Socket = real.createSocket(h, p).now()
    override fun createSocket(h: InetAddress, p: Int, l: InetAddress, lp: Int): Socket = real.createSocket(h, p, l, lp).now()
}

/**
 * Signed HTTP + real-time SSE client for Obuntu Companion.
 * Every request is signed with the phone's non-extractable P-256 key, and every response
 * (including GET /api/events handshakes) is verified against the laptop's pinned identity key.
 */
class CompanionApi(
    private val host: PairedHost,
    private val deviceKeyPair: KeyPair
) {
    private val jsonType = "application/json; charset=utf-8".toMediaType()
    private val srvPubRaw = ObuntuCrypto.unb64u(host.srvPubB64u)
    private val encPubRaw = ObuntuCrypto.unb64u(host.encPubB64u)
    private var kemPubRaw: ByteArray? = host.kemPubB64u.ifEmpty { null }?.let { ObuntuCrypto.unb64u(it) }

    /** Passwords from this phone use the ML-KEM-768 + P-256 hybrid (learnt at pairing, or at sign-in for phones
     *  paired before the computer offered it: the key is signed by the pinned identity key either way). */
    val quantumSafe: Boolean get() = kemPubRaw != null
    private val pinSpec = TlsPinSpec(
        expectedCertSha256Hex = host.tlsCertSha256.ifBlank { null },
        expectedSpkiPin = host.tlsSpkiPin.ifBlank { null },
        expectedIdentityPubRaw = srvPubRaw
    )
    private val httpClient = PinnedTlsClient.build(pinSpec, forSse = false)
    private val sseClient = PinnedTlsClient.build(pinSpec, forSse = true)

    @Volatile
    private var sessionToken: String? = null

    suspend fun fetchNativeInfo(): NativeInfo =
        NativeInfo.fromJson(signedCall("GET", "/api/native-info", null))

    suspend fun fetchCard(): CompanionCard? {
        val j = signedCall("GET", "/api/cards", null)
        val c = j.optJSONObject("card") ?: return null
        return CompanionCard.fromJson(c)
    }

    suspend fun fetchNotifications(): List<DesktopNotification> {
        val j = signedCall("GET", "/api/notifications", null)
        return parseNotifications(j.optJSONArray("items"))
    }

    suspend fun fetchSecurity(): SecurityReport = SecurityReport.fromJson(signedCall("GET", "/api/security", null))

    /** Starts one fix. The computer still asks for the administrator's approval, on its screen and on this phone. */
    suspend fun startFix(id: String) {
        signedCall("POST", "/api/security/fix", JSONObject().put("id", id))
    }

    /** What would be sent to the AI about an alert ([key] "alert", its id) or a security check ("check", its id). Sends nothing. */
    suspend fun askPreview(key: String, id: Any): AskPreview =
        AskPreview.fromJson(signedCall("POST", "/api/ask", JSONObject().put(key, id)))

    suspend fun askSend(askId: String) {
        signedCall("POST", "/api/ask", JSONObject().put("ask", askId))
    }

    suspend fun fetchAnswers(): List<AskAnswer> = AskAnswer.listFrom(signedCall("GET", "/api/ask", null).optJSONArray("answers"))

    /** Let AI fix it, one operation at a time (PROTOCOL.md section 8). [extra]: the hash that was shown, or "gone" / "still". */
    suspend fun aiFix(op: String, id: String, extra: String = ""): AiFix {
        val body = JSONObject().put("op", op).put("id", id)
        if (extra.isNotEmpty()) body.put(if (op == "answer") "answer" else "hash", extra)
        return AiFix.fromJson(signedCall("POST", "/api/ask/fix", body).getJSONObject("fix"))
    }

    suspend fun answerCard(
        card: CompanionCard,
        decision: String,
        scopes: List<String>? = null,
        remember: String? = null
    ): JSONObject {
        val body = JSONObject().apply {
            put("id", card.id)
            put("seen", card.seen)
            put("decision", decision)
            if (scopes != null) put("scopes", JSONArray(scopes))
            if (remember != null) put("remember", remember)
        }
        return signedCall("POST", "/api/answer", body)
    }

    suspend fun sendPassword(card: CompanionCard, passwordChars: CharArray): JSONObject {
        val blob = ObuntuCrypto.encryptPasswordFor(encPubRaw, kemPubRaw, passwordChars, card.id)
        val body = JSONObject().apply {
            put("id", card.id)
            put("seen", card.seen)
            put("ct", ObuntuCrypto.b64u(blob))
        }
        return signedCall("POST", "/api/password", body)
    }

    suspend fun unpair() {
        runCatching { signedCall("POST", "/api/unpair", JSONObject()) }
        sessionToken = null
    }

    /**
     * Subscribes to authenticated `GET /api/events` (SSE) and emits parsed [SseEvent] frames
     * instantaneously as cards, root password prompts, USB prompts, or notifications arrive.
     */
    fun streamEvents(): Flow<SseEvent> = flow {
        val sess = ensureSession()
        val path = "/api/events"
        val ts = (System.currentTimeMillis() / 1000L).toString()
        val nonce = ObuntuCrypto.nonce()
        val msg = ObuntuCrypto.requestMessage("GET", path, ts, nonce, ByteArray(0), sess)
        val sig = ObuntuCrypto.b64u(ObuntuCrypto.sign(deviceKeyPair.private, msg))

        val req = Request.Builder()
            .url(host.baseUrl.trimEnd('/') + path)
            .get()
            .header("Accept", "text/event-stream")
            .header("Authorization", "Bearer $sess")
            .header("X-Device", host.deviceId)
            .header("X-Ts", ts)
            .header("X-Nonce", nonce)
            .header("X-Sig", sig)
            .build()

        val call = sseClient.newCall(req)
        events = call
        call.execute().use { resp ->
            if (resp.code == 401) {
                val errBody = resp.body?.string().orEmpty()
                val errCode = runCatching { JSONObject(errBody).optString("error") }.getOrDefault("")
                sessionToken = null
                if (errCode == "session") {
                    throw CompanionApiException(401, "Session expired; reconnecting")
                }
                throw CompanionApiException(401, "This phone was unpaired on the computer", removed = true)
            }
            if (resp.code != 200) {
                throw CompanionApiException(resp.code, "Event stream refused (${resp.code})")
            }
            val srvSig = resp.header("X-Srv-Sig")
                ?: throw CompanionApiException(502, "Missing computer signature on event stream")
            val handshakeMsg = ObuntuCrypto.responseMessage(nonce, 200, "text/event-stream".toByteArray(StandardCharsets.UTF_8))
            if (!ObuntuCrypto.verify(srvPubRaw, handshakeMsg, ObuntuCrypto.unb64u(srvSig))) {
                throw CompanionApiException(502, "Could not verify computer signature on event stream")
            }

            val source = resp.body?.source() ?: throw CompanionApiException(502, "Empty SSE stream")
            var currentEvent = ""
            val dataLines = StringBuilder()

            while (currentCoroutineContext().isActive && !source.exhausted()) {
                val line = source.readUtf8Line() ?: break
                when {
                    line.isEmpty() -> {
                        if (currentEvent.isNotEmpty() && dataLines.isNotEmpty()) {
                            parseSseFrame(currentEvent, dataLines.toString())?.let { emit(it) }
                        }
                        currentEvent = ""
                        dataLines.setLength(0)
                    }
                    line.startsWith(":") -> Unit // SSE comment
                    line.startsWith("event:") -> currentEvent = line.substring(6).trim()
                    line.startsWith("data:") -> {
                        if (dataLines.isNotEmpty()) dataLines.append('\n')
                        dataLines.append(line.substring(5).trimStart())
                    }
                }
            }
        }
    }.flowOn(Dispatchers.IO)

    // ---- the computer's screen (PROTOCOL.md section 9)
    /** Puts a card on the computer: only the person there can say yes. */
    suspend fun askForView() {
        signedCall("POST", "/api/view/ask", JSONObject())
    }

    /** Asks for a session: both sides' keys are new, and the computer's half is signed by its pinned identity key. */
    suspend fun startView(mine: ViewHandshake, quality: String): ViewTicket {
        val body = JSONObject()
            .put("ec", ObuntuCrypto.b64u(mine.ecPublic))
            .put("kem", ObuntuCrypto.b64u(mine.kemPublic))
            .put("quality", quality)
        val j = signedCall("POST", "/api/view/start", body)
        val id = j.getString("session")
        val keys = mine.finish(ObuntuCrypto.unb64u(j.getString("ec")), ObuntuCrypto.unb64u(j.getString("ct")), id)
        return ViewTicket(id, j.optBoolean("control"), keys)
    }

    private val viewClient by lazy {
        // The computer sends something at least every 4 seconds: a silent connection is a dead one
        PinnedTlsClient.build(pinSpec, forSse = true).newBuilder()
            .readTimeout(12, java.util.concurrent.TimeUnit.SECONDS)
            .socketFactory(NoDelaySockets)
            .build()
    }
    @Volatile private var viewNonce = ""

    /** The video (no [writer]) or this phone's input, which stays open and is written by [writer] as things happen. */
    internal fun viewCall(view: String, writer: ((BufferedSink) -> Unit)?): Call {
        val sess = sessionToken ?: throw CompanionApiException(401, "Session expired")
        val method = if (writer == null) "GET" else "POST"
        val path = if (writer == null) "/api/view/stream" else "/api/view/input"
        val ts = (System.currentTimeMillis() / 1000L).toString()
        val nonce = ObuntuCrypto.nonce()
        val sig = ObuntuCrypto.sign(deviceKeyPair.private, ObuntuCrypto.requestMessage(method, path, ts, nonce, ByteArray(0), sess))
        val b = Request.Builder()
            .url(host.baseUrl.trimEnd('/') + path)
            .header("Authorization", "Bearer $sess")
            .header("X-Device", host.deviceId)
            .header("X-Ts", ts)
            .header("X-Nonce", nonce)
            .header("X-Sig", ObuntuCrypto.b64u(sig))
            .header("X-View", view)
        if (writer == null) {
            viewNonce = nonce
            return viewClient.newCall(b.get().build())
        }
        val body = object : RequestBody() {
            override fun contentType() = "application/octet-stream".toMediaType()
            override fun isOneShot() = true
            override fun writeTo(sink: BufferedSink) = writer(sink)
        }
        // Nothing comes back until the session is over
        return viewClient.newBuilder().readTimeout(0, java.util.concurrent.TimeUnit.SECONDS).build().newCall(b.post(body).build())
    }

    internal fun openView(call: Call): Response {
        val resp = call.execute()
        val ok = resp.code == 200 && ObuntuCrypto.verify(
            srvPubRaw,
            ObuntuCrypto.responseMessage(viewNonce, 200, "obuntu-view".toByteArray(StandardCharsets.UTF_8)),
            ObuntuCrypto.unb64u(resp.header("X-Srv-Sig").orEmpty())
        )
        if (!ok) {
            val err = if (resp.code == 200) "Could not verify the computer." else
                runCatching { JSONObject(resp.body?.string().orEmpty()).optString("error") }.getOrDefault("")
            resp.close()
            throw CompanionApiException(resp.code, err)
        }
        return resp
    }

    @Volatile private var events: Call? = null

    /** Ends [streamEvents] at once, wherever it is waiting. Not on the main thread. */
    fun closeEvents() {
        events?.cancel()
    }

    private suspend fun ensureSession(): String {
        sessionToken?.let { return it }
        val r = rawSignedFetch("POST", "/api/session", JSONObject(), "")
        if (r.status == 401) {
            throw CompanionApiException(401, "This phone was unpaired on the computer", removed = true)
        }
        if (r.status != 200 || !r.verified) {
            throw CompanionApiException(r.status, "Could not verify computer during sign-in")
        }
        val encPub = r.data.optString("enc_pub")
        val encSig = r.data.optString("enc_sig")
        if (encPub != host.encPubB64u ||
            !ObuntuCrypto.verify(srvPubRaw, ObuntuCrypto.encMessage(ObuntuCrypto.unb64u(encPub)), ObuntuCrypto.unb64u(encSig))
        ) {
            throw CompanionApiException(502, "Computer encryption key mismatch")
        }
        // The ML-KEM key must stay exactly what was pinned at pairing: dropping it would silently downgrade to P-256
        val kemNow = trustedKem(srvPubRaw, r.data)
        if (host.kemPubB64u.isNotEmpty() && (kemNow == null || ObuntuCrypto.b64u(kemNow) != host.kemPubB64u)) {
            throw CompanionApiException(502, "The computer's post-quantum key changed or disappeared.")
        }
        if (kemPubRaw == null && kemNow != null) kemPubRaw = kemNow
        val tok = r.data.getString("session")
        sessionToken = tok
        return tok
    }

    private suspend fun signedCall(method: String, path: String, bodyObj: JSONObject?, retried: Boolean = false): JSONObject {
        val sess = ensureSession()
        val r = try {
            rawSignedFetch(method, path, bodyObj, sess)
        } catch (e: IOException) {
            // A kept-alive connection the computer already closed (its service restarted, Wi-Fi changed) fails at once
            // with "unexpected end of stream": drop the stale connections and try once more on a fresh one. Safe for
            // answers too: a request the computer did get comes back as "no longer waiting".
            if (e is CompanionApiException) throw e
            httpClient.connectionPool.evictAll()
            rawSignedFetch(method, path, bodyObj, sess)
        }
        if (r.status == 401 && r.data.optString("error") == "session" && !retried) {
            sessionToken = null
            return signedCall(method, path, bodyObj, retried = true)
        }
        if (r.status == 401) {
            sessionToken = null
            throw CompanionApiException(401, "This phone was unpaired on the computer", removed = true)
        }
        if (r.status == 200 && !r.verified) {
            throw CompanionApiException(502, "Response signature could not be verified")
        }
        if (r.status != 200) {
            val said = r.data.optString("message").ifEmpty { r.data.optString("error", "Request failed (${r.status})") }
            throw CompanionApiException(r.status, said)
        }
        return r.data
    }

    private data class SignedResponse(val status: Int, val verified: Boolean, val data: JSONObject)

    private suspend fun rawSignedFetch(
        method: String,
        path: String,
        bodyObj: JSONObject?,
        session: String
    ): SignedResponse = withContext(Dispatchers.IO) {
        val bodyBytes = bodyObj?.toString()?.toByteArray(StandardCharsets.UTF_8) ?: ByteArray(0)
        val ts = (System.currentTimeMillis() / 1000L).toString()
        val nonce = ObuntuCrypto.nonce()
        val sig = ObuntuCrypto.sign(deviceKeyPair.private, ObuntuCrypto.requestMessage(method, path, ts, nonce, bodyBytes, session))

        val builder = Request.Builder()
            .url(host.baseUrl.trimEnd('/') + path)
            .header("X-Device", host.deviceId)
            .header("X-Ts", ts)
            .header("X-Nonce", nonce)
            .header("X-Sig", ObuntuCrypto.b64u(sig))
        if (session.isNotEmpty()) builder.header("Authorization", "Bearer $session")
        if (method == "POST") {
            builder.post(bodyBytes.toRequestBody(jsonType))
        } else {
            builder.get()
        }

        httpClient.newCall(builder.build()).execute().use { resp ->
            val rawBody = resp.body?.bytes() ?: ByteArray(0)
            val srvSig = resp.header("X-Srv-Sig")
            val verified = !srvSig.isNullOrBlank() && ObuntuCrypto.verify(
                srvPubRaw,
                ObuntuCrypto.responseMessage(nonce, resp.code, rawBody),
                ObuntuCrypto.unb64u(srvSig)
            )
            val data = runCatching { JSONObject(String(rawBody, StandardCharsets.UTF_8)) }.getOrDefault(JSONObject())
            SignedResponse(resp.code, verified, data)
        }
    }

    companion object {
        /** Finds the computer at the first of the QR's addresses that answers (Wi-Fi or Tailscale, whichever works). */
        suspend fun fetchPairKey(qr: QrPairingPayload): PairKeyResult = withContext(Dispatchers.IO) {
            var last: Exception? = null
            for (base in qr.allBaseUrls()) {
                if (!PinnedTlsClient.isPrivateOrTailscaleUrl(base)) continue
                try {
                    return@withContext fetchPairKeyAt(qr, base)
                } catch (e: CompanionApiException) {
                    if (e.status == 502) throw e          // reached the wrong computer: never try to work around that
                    last = e
                } catch (e: Exception) {
                    last = e
                }
            }
            throw CompanionApiException(503, "Can't reach your computer. Make sure this phone is on the same Wi-Fi, or Tailscale is on." +
                (last?.message?.let { " ($it)" } ?: ""))
        }

        private fun fetchPairKeyAt(qr: QrPairingPayload, base: String): PairKeyResult {
            val client = PinnedTlsClient.build(
                TlsPinSpec(
                    expectedSpkiPin = qr.spkiPinB64u,
                    expectedIdentityFingerprint = qr.identityFingerprint
                )
            ).newBuilder().connectTimeout(4, java.util.concurrent.TimeUnit.SECONDS).build()
            val req = Request.Builder().url(base.trimEnd('/') + "/api/pairkey").get().build()
            client.newCall(req).execute().use { resp ->
                if (resp.code != 200) throw CompanionApiException(resp.code, "Could not reach computer (${resp.code})")
                val j = JSONObject(resp.body?.string().orEmpty())
                val srvPub = ObuntuCrypto.unb64u(j.getString("srv_pub"))
                val encPub = ObuntuCrypto.unb64u(j.getString("enc_pub"))
                val encSig = ObuntuCrypto.unb64u(j.getString("enc_sig"))
                if (ObuntuCrypto.fingerprint(srvPub) != qr.identityFingerprint ||
                    !ObuntuCrypto.verify(srvPub, ObuntuCrypto.encMessage(encPub), encSig)
                ) {
                    throw CompanionApiException(502, "Computer identity does not match the QR code.")
                }
                return PairKeyResult(user = j.optString("user", ""), srvPubRaw = srvPub, encPubRaw = encPub,
                    kemPubRaw = trustedKem(srvPub, j), baseUrl = base)
            }
        }

        suspend fun pairDevice(
            qr: QrPairingPayload,
            deviceName: String,
            loginPasswordChars: CharArray,
            keyAlias: String
        ): PairedHost = withContext(Dispatchers.IO) {
            val pk = fetchPairKey(qr)
            val kp = ObuntuCrypto.generateOrLoadKeystoreKey(keyAlias)
            val nonce = ObuntuCrypto.nonce()
            val cleanName = deviceName.trim().ifEmpty { "Phone" }.take(32)
            val sig = ObuntuCrypto.sign(kp.private, ObuntuCrypto.pairMessage(qr.token, cleanName, nonce))
            val pwBlob = ObuntuCrypto.encryptPasswordFor(pk.encPubRaw, pk.kemPubRaw, loginPasswordChars, ObuntuCrypto.pairBind(qr.token, nonce))

            val payload = JSONObject().apply {
                put("token", qr.token)
                put("name", cleanName)
                put("pub", ObuntuCrypto.b64u(ObuntuCrypto.pubRaw(kp.public)))
                put("nonce", nonce)
                put("sig", ObuntuCrypto.b64u(sig))
                put("pw", ObuntuCrypto.b64u(pwBlob))
            }

            val client = PinnedTlsClient.build(
                TlsPinSpec(expectedSpkiPin = qr.spkiPinB64u, expectedIdentityPubRaw = pk.srvPubRaw)
            )
            val req = Request.Builder()
                .url(pk.baseUrl.ifEmpty { qr.baseUrl }.trimEnd('/') + "/api/pair")
                .post(payload.toString().toByteArray(StandardCharsets.UTF_8).toRequestBody("application/json; charset=utf-8".toMediaType()))
                .build()

            client.newCall(req).execute().use { resp ->
                val rawBody = resp.body?.bytes() ?: ByteArray(0)
                val j = runCatching { JSONObject(String(rawBody, StandardCharsets.UTF_8)) }.getOrDefault(JSONObject())
                when {
                    resp.code == 403 && j.optString("error") == "password" ->
                        throw CompanionApiException(403, "Incorrect computer login password. Try again.")
                    resp.code == 409 ->
                        throw CompanionApiException(409, j.optString("error", "Too many phones are paired."))
                    resp.code == 429 ->
                        throw CompanionApiException(429, j.optString("error", "Too many attempts. Wait five minutes."))
                    resp.code != 200 ->
                        throw CompanionApiException(resp.code, "Pairing code expired or rejected.")
                }
                val srvPub = ObuntuCrypto.unb64u(j.getString("srv_pub"))
                val encPub = ObuntuCrypto.unb64u(j.getString("enc_pub"))
                val encSig = ObuntuCrypto.unb64u(j.getString("enc_sig"))
                val srvSig = resp.header("X-Srv-Sig").orEmpty()
                val valid = ObuntuCrypto.fingerprint(srvPub) == qr.identityFingerprint &&
                    srvSig.isNotBlank() &&
                    ObuntuCrypto.verify(srvPub, ObuntuCrypto.responseMessage(nonce, resp.code, rawBody), ObuntuCrypto.unb64u(srvSig)) &&
                    ObuntuCrypto.verify(srvPub, ObuntuCrypto.encMessage(encPub), encSig)
                if (!valid) {
                    throw CompanionApiException(502, "Computer response signature could not be verified.")
                }
                var host = PairedHost(
                    deviceId = j.getString("device"),
                    deviceName = j.optString("name", cleanName),
                    baseUrl = pk.baseUrl.ifEmpty { qr.baseUrl },
                    altBaseUrls = qr.allBaseUrls().filter { it != pk.baseUrl.ifEmpty { qr.baseUrl } },
                    keyAlias = keyAlias,
                    srvPubB64u = j.getString("srv_pub"),
                    encPubB64u = j.getString("enc_pub"),
                    kemPubB64u = trustedKem(srvPub, j)?.let { ObuntuCrypto.b64u(it) } ?: "",
                    tlsSpkiPin = qr.spkiPinB64u.orEmpty(),
                    loginUser = pk.user
                )
                // Immediately fetch /api/native-info to lock in the leaf cert SHA-256 and SPKI pin.
                runCatching {
                    val info = CompanionApi(host, kp).fetchNativeInfo()
                    host = host.copy(
                        tlsCertSha256 = info.tlsCertSha256,
                        tlsSpkiPin = info.tlsSpkiPin.ifBlank { host.tlsSpkiPin }
                    )
                }
                host
            }
        }

        internal fun parseSseFrame(eventType: String, jsonText: String): SseEvent? {
            val j = runCatching { JSONObject(jsonText) }.getOrNull() ?: return null
            return when (eventType) {
                "hello" -> SseEvent.Hello(
                    device = j.optString("device"),
                    name = j.optString("name"),
                    polkit = j.optBoolean("polkit", false),
                    locked = j.optBoolean("locked", false)
                )
                "card" -> j.optJSONObject("card")?.let { SseEvent.Card(CompanionCard.fromJson(it)) }
                "cleared" -> SseEvent.Cleared(id = j.optString("id"), reason = j.optString("reason", "cleared"))
                "notification" -> SseEvent.Notification(parseNotifications(j.optJSONArray("items")))
                "insight" -> SseEvent.Insight(AskAnswer.listFrom(j.optJSONArray("answers")))
                "ping" -> SseEvent.Ping(ts = j.optDouble("ts", 0.0))
                else -> null
            }
        }

        private fun parseNotifications(arr: JSONArray?): List<DesktopNotification> {
            if (arr == null) return emptyList()
            val out = mutableListOf<DesktopNotification>()
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let { out += DesktopNotification.fromJson(it) }
            }
            return out
        }
    }
}
