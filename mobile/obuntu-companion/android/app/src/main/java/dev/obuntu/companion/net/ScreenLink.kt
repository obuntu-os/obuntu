package dev.obuntu.companion.net

import android.os.SystemClock
import dev.obuntu.companion.crypto.RecordBox
import dev.obuntu.companion.crypto.ViewHandshake
import dev.obuntu.companion.crypto.ViewKeys
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.runBlocking
import okhttp3.Call
import okio.BufferedSink
import org.json.JSONArray
import org.json.JSONObject
import java.util.ArrayDeque
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.thread
import kotlin.concurrent.withLock

/** What a start answered: the session's id, its keys, and whether this phone may also use the computer. */
class ViewTicket(val session: String, val control: Boolean, val keys: ViewKeys)

sealed interface ScreenState {
    data object Connecting : ScreenState
    data class Showing(val width: Int, val height: Int, val quality: String, val control: Boolean) : ScreenState
    /** [reason] as the computer gives it (locked, stopped, off, privacy, screen, replaced), or "connection" / "message". */
    data class Ended(val reason: String, val message: String = "") : ScreenState
}

/** Where the pictures go. Called on the link's own thread. */
interface PictureSink {
    fun begin(width: Int, height: Int)
    fun picture(key: Boolean, h264: ByteArray)
}

/**
 * One view of the computer's screen: keys for this session, the video coming in, this phone's taps and typing going out.
 * [connect] is asked anew for each try, so a switch between Wi-Fi and Tailscale uses the address that answers now.
 * [close] ends it on both sides. Everything on the wire carries its own encryption on top of TLS.
 */
class ScreenLink(private val connect: () -> CompanionApi, private val quality: String, private val sink: PictureSink) {
    private val _state = MutableStateFlow<ScreenState>(ScreenState.Connecting)
    val state: StateFlow<ScreenState> = _state.asStateFlow()

    @Volatile private var closed = false
    @Volatile private var video: Call? = null
    @Volatile private var input: Call? = null
    private val lock = ReentrantLock()
    private val more = lock.newCondition()
    private val waiting = ArrayDeque<JSONObject>()

    fun open() {
        thread(name = "screen-video", isDaemon = true) { run() }
    }

    fun close() {
        closed = true
        lock.withLock { more.signalAll() }
        // cancel() may touch the network, which Android forbids on the main thread
        thread(name = "screen-close", isDaemon = true) { drop() }
    }

    private fun drop() {
        video?.cancel()
        input?.cancel()
    }

    private fun run() {
        var tries = 0
        var shown = false
        while (!closed) {
            val began = SystemClock.elapsedRealtime()
            val end = once()
            stopInput()
            if (closed) return
            shown = shown || _state.value is ScreenState.Showing
            // A network change (Wi-Fi to mobile) drops the connection: pick it up again by itself, but don't go on for ever
            if (SystemClock.elapsedRealtime() - began > 15_000) tries = 0
            if (end.reason != "connection" || !shown || ++tries > 3) {
                _state.value = end
                return
            }
            _state.value = ScreenState.Connecting
            SystemClock.sleep(600L * tries)
        }
    }

    private fun once(): ScreenState.Ended {
        try {
            val api = connect()
            val ticket = runBlocking { api.startView(ViewHandshake.create(), quality) }
            val box = RecordBox(ticket.keys.video, ticket.session)
            val call = api.viewCall(ticket.session, null)
            video = call
            if (closed) return ScreenState.Ended("closed")
            api.openView(call).use { resp ->
                val src = resp.body!!.source()
                while (!closed) {
                    val size = src.readInt()
                    if (size < 17 || size > MAX_RECORD) return ScreenState.Ended("tampered")
                    val rec = src.readByteArray(size.toLong())
                    val plain = try {
                        box.open(rec)
                    } catch (_: java.security.GeneralSecurityException) {
                        return ScreenState.Ended("tampered")
                    }
                    when (plain[0].toInt()) {
                        INFO -> {
                            val j = JSONObject(String(plain, 1, plain.size - 1, Charsets.UTF_8))
                            val now = ScreenState.Showing(j.getInt("w"), j.getInt("h"), j.optString("quality"), j.optBoolean("control"))
                            sink.begin(now.width, now.height)
                            if (now.control && input == null) startInput(api, ticket)
                            _state.value = now
                        }
                        KEY, DELTA -> sink.picture(plain[0].toInt() == KEY, plain.copyOfRange(1, plain.size))
                        END -> return ScreenState.Ended(JSONObject(String(plain, 1, plain.size - 1, Charsets.UTF_8)).optString("reason"))
                    }
                }
            }
            return ScreenState.Ended("closed")
        } catch (e: CompanionApiException) {
            // 409 "over": the session went away between the two calls; try again like any lost connection
            return if (e.message == "over") ScreenState.Ended("connection") else ScreenState.Ended("message", e.message.orEmpty())
        } catch (_: java.io.IOException) {
            return ScreenState.Ended("connection")
        } catch (e: Exception) {
            return ScreenState.Ended("message", e.message ?: "Something went wrong.")
        }
    }

    // ---- taps, scrolling and typing
    private fun send(e: JSONObject) {
        lock.withLock {
            val last = waiting.peekLast()
            // Only the newest place matters while the finger is still moving
            if (last != null && last.optString("t") == "move" && e.optString("t") == "move") waiting.pollLast()
            if (waiting.size < 400) waiting.addLast(e)
            more.signalAll()
        }
    }

    private fun at(t: String, x: Float, y: Float) = JSONObject().put("t", t).put("x", x.toDouble()).put("y", y.toDouble())

    fun move(x: Float, y: Float) = send(at("move", x, y))
    fun click(x: Float, y: Float, right: Boolean = false) = send(at("click", x, y).put("b", if (right) "right" else "left"))
    fun press(x: Float, y: Float) = send(at("down", x, y))
    fun release(x: Float, y: Float) = send(at("up", x, y))
    fun scroll(down: Int, right: Int) = send(JSONObject().put("t", "scroll").put("y", down).put("x2", right))
    fun text(s: String) {
        if (s.isEmpty()) return
        var i = 0
        while (i < s.length) {
            val end = minOf(i + MAX_TEXT_CHUNK, s.length)
            send(JSONObject().put("t", "text").put("s", s.substring(i, end)))
            i = end
        }
    }
    fun key(k: String, mods: List<String> = emptyList()) = send(JSONObject().put("t", "key").put("k", k).put("m", JSONArray(mods)))
    fun action(a: String) = send(JSONObject().put("t", "action").put("a", a))

    private fun startInput(api: CompanionApi, ticket: ViewTicket) {
        lock.withLock { waiting.clear() }
        val box = RecordBox(ticket.keys.input, ticket.session)
        val call = api.viewCall(ticket.session) { out -> pump(out, box) }
        input = call
        thread(name = "screen-input", isDaemon = true) {
            try {
                call.execute().close()
            } catch (_: Exception) {
                // Handled below: if this input connection died mid-session, tear down video so run() reconnects both.
            } finally {
                if (!closed && input === call) {
                    input = null
                    video?.cancel()
                }
            }
        }
    }

    private fun stopInput() {
        input?.cancel()
        input = null
        lock.withLock { more.signalAll() }
    }

    private fun pump(out: BufferedSink, box: RecordBox) {
        val mine = input
        while (!closed && input === mine) {
            val e = lock.withLock {
                if (waiting.isEmpty()) more.await(KEEP_ALIVE_MS, TimeUnit.MILLISECONDS)
                waiting.pollFirst()
            }
            if (e != null) out.write(box.seal(0, e.toString().toByteArray(Charsets.UTF_8))) else out.write(box.seal(ALIVE, ByteArray(0)))
            out.flush()
        }
    }

    private companion object {
        const val INFO = 0
        const val KEY = 1
        const val DELTA = 2
        const val END = 3
        const val ALIVE = 1
        const val KEEP_ALIVE_MS = 4_000L
        const val MAX_TEXT_CHUNK = 400
        const val MAX_RECORD = 16 * 1024 * 1024
    }
}
