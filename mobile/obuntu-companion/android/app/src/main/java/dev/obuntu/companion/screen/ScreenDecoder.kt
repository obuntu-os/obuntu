package dev.obuntu.companion.screen

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import android.view.Surface
import dev.obuntu.companion.net.PictureSink
import java.nio.ByteBuffer
import kotlin.concurrent.thread

/** Splits the parameter sets (SPS, PPS) off the front of a whole H.264 picture: the decoder is set up with them. */
internal fun parameterSets(h264: ByteArray): Pair<ByteArray, ByteArray>? {
    val starts = mutableListOf<Int>()
    var i = 0
    while (i + 3 < h264.size) {
        if (h264[i].toInt() == 0 && h264[i + 1].toInt() == 0 && h264[i + 2].toInt() == 1) {
            starts += i
            if (h264[i + 3].toInt() and 0x1f in 1..5) break        // the picture itself: nothing to look for after it
            i += 3
        } else i++
    }
    var sps: ByteArray? = null
    var pps: ByteArray? = null
    starts.forEachIndexed { n, at ->
        var end = starts.getOrElse(n + 1) { h264.size }
        while (end > at + 4 && h264[end - 1].toInt() == 0) end--   // the next start code's leading zero
        val unit = byteArrayOf(0) + h264.copyOfRange(at, end)
        when (h264[at + 3].toInt() and 0x1f) {
            7 -> sps = sps ?: unit
            8 -> pps = pps ?: unit
        }
    }
    return Pair(sps ?: return null, pps ?: return null)
}

/** Shows the computer's H.264 pictures on a freshly bound [Surface] with the phone's video chip, each as soon as it is ready. */
class ScreenDecoder(private val surfaceFactory: () -> Surface?, private val onFirstPicture: () -> Unit) : PictureSink {
    private var codec: MediaCodec? = null
    private var activeSurface: Surface? = null
    private var width = 0
    private var height = 0
    private var fed = 0L
    @Volatile private var stopped = false

    @Synchronized
    override fun begin(width: Int, height: Int) {
        drop()
        this.width = width
        this.height = height
    }

    @Synchronized
    override fun picture(key: Boolean, h264: ByteArray) {
        if (stopped) return
        try {
            val c = codec ?: (if (key) start(h264) else null) ?: return
            var slot: Int
            var waited = 0
            do {
                slot = c.dequeueInputBuffer(20_000)
                waited++
            } while (slot < 0 && waited < 50 && !stopped)
            if (slot < 0) {
                Log.w(TAG, "dequeueInputBuffer timed out; resetting decoder")
                return drop()                                      // stuck: begins again at the next whole picture
            }
            val buf = c.getInputBuffer(slot) ?: return
            if (h264.size > buf.capacity()) {
                c.queueInputBuffer(slot, 0, 0, 0, 0)
                Log.w(TAG, "frame ${h264.size} > input buffer ${buf.capacity()}; resetting decoder")
                return drop()
            }
            buf.clear()
            buf.put(h264)
            c.queueInputBuffer(slot, 0, h264.size, fed++ * FRAME_US, if (key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
        } catch (e: IllegalStateException) {
            Log.w(TAG, "MediaCodec IllegalStateException in picture(); resetting", e)
            drop()
        }
    }

    private fun configureCodec(sps: ByteArray, pps: ByteArray, surface: Surface, lowLatency: Boolean): MediaCodec {
        val f = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setByteBuffer("csd-0", ByteBuffer.wrap(sps))
            setByteBuffer("csd-1", ByteBuffer.wrap(pps))
            setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxOf(width * height, 1 shl 20))
            setInteger(MediaFormat.KEY_PRIORITY, 0)
        }
        val c = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        try {
            if (lowLatency && Build.VERSION.SDK_INT >= 30 &&
                c.codecInfo.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                    .isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency)
            ) {
                f.setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
            c.configure(f, surface, null, 0)
            c.start()
            return c
        } catch (e: Exception) {
            runCatching { c.release() }
            throw e
        }
    }

    private fun start(first: ByteArray): MediaCodec? {
        val (sps, pps) = parameterSets(first) ?: return null
        val surf = surfaceFactory() ?: return null
        val c = try {
            configureCodec(sps, pps, surf, lowLatency = true)
        } catch (e: Exception) {
            Log.w(TAG, "Low-latency MediaCodec configure failed; retrying standard mode", e)
            try {
                configureCodec(sps, pps, surf, lowLatency = false)
            } catch (e2: Exception) {
                Log.w(TAG, "MediaCodec configure failed", e2)
                runCatching { surf.release() }
                return null
            }
        }
        activeSurface = surf
        codec = c
        thread(name = "screen-show", isDaemon = true) { show(c) }
        return c
    }

    /** Puts finished pictures on screen; when several are ready, only the newest. Ends when the decoder is released. */
    private fun show(c: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        var first = true
        try {
            while (!stopped && codec === c) {
                var got = c.dequeueOutputBuffer(info, 100_000)
                if (got < 0) continue
                while (true) {
                    val next = c.dequeueOutputBuffer(info, 0)
                    if (next < 0) break
                    c.releaseOutputBuffer(got, false)
                    got = next
                }
                c.releaseOutputBuffer(got, true)
                if (first) {
                    first = false
                    onFirstPicture()
                }
            }
        } catch (_: IllegalStateException) {
            // released while waiting: that is how it ends
        }
    }

    private fun drop() {
        val c = codec
        val s = activeSurface
        codec = null
        activeSurface = null
        if (c != null) {
            runCatching { c.stop() }
            runCatching { c.release() }
        }
        if (s != null) {
            runCatching { s.release() }
        }
    }

    fun close() {
        stopped = true
        synchronized(this) { drop() }
    }

    private companion object {
        const val TAG = "ScreenDecoder"
        const val FRAME_US = 33_333L
    }
}
