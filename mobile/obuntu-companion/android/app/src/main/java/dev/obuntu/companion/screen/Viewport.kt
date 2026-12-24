package dev.obuntu.companion.screen

/** Where the computer's picture sits in the space the phone has for it: fitted whole, then zoomed and moved by the fingers. */
data class Viewport(
    val boxW: Float = 0f, val boxH: Float = 0f,
    val picW: Int = 0, val picH: Int = 0,
    val zoom: Float = 1f, val dx: Float = 0f, val dy: Float = 0f,
    /** The space without the keyboard: the picture keeps this size while typing instead of shrinking. */
    val fullH: Float = boxH
) {
    private val fit: Float get() = if (picW == 0 || picH == 0) 0f else minOf(boxW / picW, fullH / picH)
    val width: Float get() = picW * fit
    val height: Float get() = picH * fit
    private val left: Float get() = boxW / 2 + dx - width * zoom / 2
    private val top: Float get() = boxH / 2 + dy - height * zoom / 2

    /** The point of the picture under a finger, 0..1 each way; null beside the picture. */
    fun pointAt(x: Float, y: Float): Pair<Float, Float>? {
        if (width <= 0f || height <= 0f) return null
        val px = (x - left) / (width * zoom)
        val py = (y - top) / (height * zoom)
        return if (px in 0f..1f && py in 0f..1f) Pair(px, py) else null
    }

    /** The same, held at the edge: a drag may leave the picture. */
    fun nearest(x: Float, y: Float): Pair<Float, Float> =
        if (width <= 0f || height <= 0f) Pair(0f, 0f)
        else Pair(((x - left) / (width * zoom)).coerceIn(0f, 1f), ((y - top) / (height * zoom)).coerceIn(0f, 1f))

    /** Zoom by [by] around a point between the fingers, and move with them. The picture never leaves an empty gap it could fill. */
    fun pinch(cx: Float, cy: Float, by: Float, moveX: Float, moveY: Float): Viewport {
        val z = (zoom * by).coerceIn(1f, MAX)
        val k = z / zoom
        val ox = cx - boxW / 2
        val oy = cy - boxH / 2
        return copy(zoom = z, dx = ox - (ox - dx) * k + moveX, dy = oy - (oy - dy) * k + moveY).kept()
    }

    /** The space changed. With the keyboard up, the picture keeps the size it has in [full], and [lookAt] (0..1 down the picture) moves to the middle of what is left. */
    fun resized(w: Float, h: Float, full: Float, keyboard: Boolean, lookAt: Float): Viewport {
        val v = copy(boxW = w, boxH = h, fullH = if (keyboard) maxOf(h, full) else h)
        return (if (keyboard) v.copy(dy = v.height * v.zoom * (0.5f - lookAt)) else v).kept()
    }

    fun kept(): Viewport {
        val mx = maxOf(0f, (width * zoom - boxW) / 2)
        val my = maxOf(0f, (height * zoom - boxH) / 2)
        return copy(dx = dx.coerceIn(-mx, mx) + 0f, dy = dy.coerceIn(-my, my) + 0f)       // + 0f: never minus zero
    }

    companion object {
        const val MAX = 6f
    }
}
