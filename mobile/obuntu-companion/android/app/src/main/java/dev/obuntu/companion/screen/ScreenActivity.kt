package dev.obuntu.companion.screen

import android.content.Context
import android.content.Intent
import android.content.res.Configuration
import android.graphics.SurfaceTexture
import android.os.Build
import android.os.Bundle
import android.view.Surface
import android.view.TextureView
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Apps
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Fullscreen
import androidx.compose.material.icons.outlined.GridView
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.material.icons.outlined.MoreVert
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface as Panel
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerEventTimeoutCancellationException
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.lifecycleScope
import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.net.CompanionApi
import dev.obuntu.companion.net.ScreenLink
import dev.obuntu.companion.net.ScreenState
import dev.obuntu.companion.security.BiometricGate
import dev.obuntu.companion.security.DeviceStore
import dev.obuntu.companion.ui.ObuntuCompanionTheme
import dev.obuntu.companion.ui.ObuntuMuted
import dev.obuntu.companion.ui.ObuntuSurface
import dev.obuntu.companion.ui.ObuntuText
import kotlinx.coroutines.launch
import kotlin.math.abs

/**
 * The computer's screen on this phone. It asks for the fingerprint first, lasts only while it is in front, and leaves
 * nothing behind: no pictures are kept, and the list of recent apps shows it blank.
 */
class ScreenActivity : FragmentActivity() {
    private var link by mutableStateOf<ScreenLink?>(null)
    private var decoder: ScreenDecoder? = null
    @Volatile private var screenTexture: SurfaceTexture? = null
    private var unlocked = false
    private var asking = false
    private var seen by mutableStateOf(false)
    private var refused by mutableStateOf("")
    private var quality by mutableStateOf("auto")
    private lateinit var keyboard: KeyboardView
    private var lastTapY = 0.5f
    private var ctrl by mutableStateOf(false)
    private var alt by mutableStateOf(false)
    private val prefs by lazy { getSharedPreferences("screen", Context.MODE_PRIVATE) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        quality = prefs.getString("quality", "auto") ?: "auto"
        keyboard = KeyboardView(this).apply {
            onText = { s ->
                val mods = takeMods()
                if (mods.isEmpty()) link?.text(s) else s.forEach { link?.key(it.lowercase(), mods) }
            }
            onKey = { k -> link?.key(k, takeMods()) }
        }
        setContent { ObuntuCompanionTheme { Content() } }
    }

    private fun takeMods(): List<String> {
        val m = listOfNotNull(if (ctrl) "ctrl" else null, if (alt) "alt" else null)
        ctrl = false
        alt = false
        return m
    }

    override fun onStart() {
        super.onStart()
        begin()
    }

    /** Out of sight = over. Coming back asks for the fingerprint again. */
    override fun onStop() {
        super.onStop()
        end()
        if (!asking) unlocked = false
    }

    private fun begin() {
        if (unlocked) return connect()
        if (asking) return
        asking = true
        refused = ""
        lifecycleScope.launch {
            val ok = if (BiometricGate.isAvailable(this@ScreenActivity)) {
                BiometricGate.authenticate(this@ScreenActivity, "See your computer's screen", "Confirm it's you").isSuccess
            } else {
                refused = "Set a screen lock on this phone first."
                false
            }
            asking = false
            if (ok) {
                unlocked = true
                connect()
            } else if (refused.isEmpty()) {
                refused = "Not confirmed."
            }
        }
    }

    private fun connect() {
        val st = screenTexture ?: return                // the picture's place is not ready yet: it calls again
        val store = DeviceStore(this)
        val host = store.activeHost() ?: return finish()
        if (!unlocked) return
        end()
        val d = ScreenDecoder({ screenTexture?.takeIf { it === st }?.let { Surface(it) } }) { runOnUiThread { seen = true } }
        val l = ScreenLink({ (store.activeHost() ?: host).let { CompanionApi(it, ObuntuCrypto.generateOrLoadKeystoreKey(it.keyAlias)) } }, quality, d)
        decoder = d
        link = l
        l.open()
    }

    private fun end() {
        link?.close()
        link = null
        // The video chip can take a moment to let go: not on the thread that draws
        decoder?.let { d -> kotlin.concurrent.thread(isDaemon = true) { d.close() } }
        decoder = null
        seen = false
    }

    private fun choose(q: String) {
        quality = q
        prefs.edit().putString("quality", q).apply()
        connect()
    }

    // ------------------------------------------------------------------ what it looks like
    @OptIn(ExperimentalLayoutApi::class)
    @Composable
    private fun Content() {
        val typing = WindowInsets.isImeVisible
        val now = link
        val state: ScreenState = now?.state?.collectAsState()?.value ?: ScreenState.Connecting
        val wide = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        var bar by remember { mutableStateOf(true) }
        var whole by remember { mutableStateOf(0f) }
        val barHeight = with(LocalDensity.current) { 48.dp.toPx() }
        val control = (state as? ScreenState.Showing)?.control == true

        LaunchedEffect(wide) {
            val bars = WindowInsetsControllerCompat(window, window.decorView)
            bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            if (wide) bars.hide(WindowInsetsCompat.Type.systemBars()) else bars.show(WindowInsetsCompat.Type.systemBars())
        }
        Column(Modifier.fillMaxSize().background(Color.Black).windowInsetsPadding(WindowInsets.systemBars.union(WindowInsets.displayCutout))
            .onSizeChanged { whole = it.height.toFloat() }.imePadding()) {
            Box(Modifier.weight(1f).fillMaxWidth()) {
                Picture(state, control, typing, whole - barHeight) { bar = !bar }
                when {
                    refused.isNotEmpty() -> Notice("Not opened", refused, "Try again", { begin() })
                    state is ScreenState.Ended -> {
                        val (title, text) = ending(state)
                        Notice(title, text, "Try again", { connect() })
                    }
                    !seen -> Column(Modifier.align(Alignment.Center), horizontalAlignment = Alignment.CenterHorizontally) {
                        CircularProgressIndicator()
                        Spacer(Modifier.height(12.dp))
                        Text("Connecting…", color = ObuntuMuted)
                    }
                }
                AndroidView(factory = { keyboard }, modifier = Modifier.size(1.dp))
                if (wide && !bar && !typing && state is ScreenState.Showing) {
                    BarButton(Icons.Outlined.MoreVert, "Show the buttons", Modifier.align(Alignment.BottomEnd)) { bar = true }
                }
            }
            if (typing && control) KeyRow()
            if (if (wide) bar && !typing else true) Buttons(state, control, wide, typing) { bar = false }
        }
    }

    @Composable
    private fun Picture(state: ScreenState, control: Boolean, typing: Boolean, full: Float, onTapWatching: () -> Unit) {
        val showing = state as? ScreenState.Showing
        var view by remember { mutableStateOf(Viewport()) }
        LaunchedEffect(showing?.width, showing?.height) {
            if (showing != null) view = view.copy(picW = showing.width, picH = showing.height).kept()
        }
        val canUse by rememberUpdatedState(control)
        val room by rememberUpdatedState(full)
        val keys by rememberUpdatedState(typing)
        val haptic = LocalHapticFeedback.current
        val step = with(LocalDensity.current) { 22.dp.toPx() }
        val density = LocalDensity.current

        Box(
            Modifier.fillMaxSize().clipToBounds()
                .onSizeChanged { view = view.resized(it.width.toFloat(), it.height.toFloat(), room, keys, lastTapY) }
                .pointerInput(Unit) {
                    val slop = viewConfiguration.touchSlop
                    awaitEachGesture {
                        val down = awaitFirstDown()
                        val start = down.position
                        var mode = "maybe"                       // maybe | scroll | drag | pinch | held
                        var last = start
                        var restX = 0f
                        var restY = 0f
                        var two = false
                        var pinched = 0f
                        try {
                            withTimeout(viewConfiguration.longPressTimeoutMillis) {
                                while (true) {
                                    val e = awaitPointerEvent()
                                    if (e.changes.size > 1) { two = true; mode = "pinch"; break }
                                    val c = e.changes.first()
                                    if (!c.pressed) { mode = "tap"; break }
                                    if ((c.position - start).getDistance() > slop) { mode = "scroll"; last = c.position; break }
                                }
                            }
                        } catch (_: PointerEventTimeoutCancellationException) {
                            mode = "held"
                            if (canUse) haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        }
                        if (mode == "tap") {
                            if (!canUse) onTapWatching()
                            else view.pointAt(start.x, start.y)?.let { (x, y) -> lastTapY = y; link?.click(x, y) }
                            return@awaitEachGesture
                        }
                        if (mode == "scroll" && canUse) view.pointAt(start.x, start.y)?.let { (x, y) -> link?.move(x, y) }
                        while (true) {
                            val e = awaitPointerEvent()
                            val pressed = e.changes.filter { it.pressed }
                            if (pressed.size > 1 && mode != "drag") { two = true; mode = "pinch" }
                            if (pressed.isEmpty()) break
                            val c = pressed.first()
                            when (mode) {
                                "pinch" -> if (pressed.size > 1) {
                                    val by = e.calculateZoom()
                                    val pan = e.calculatePan()
                                    val at = e.calculateCentroid(useCurrent = false)
                                    pinched += abs(by - 1f) * 200f + pan.getDistance()
                                    if (pinched > slop) view = view.pinch(at.x, at.y, by, pan.x, pan.y)
                                }
                                "held" -> if (canUse && (c.position - start).getDistance() > slop) {
                                    mode = "drag"
                                    val (x, y) = view.nearest(start.x, start.y)
                                    link?.press(x, y)
                                }
                                "drag" -> view.nearest(c.position.x, c.position.y).let { (x, y) -> link?.move(x, y) }
                                "scroll" -> {
                                    val d = c.position - last
                                    last = c.position
                                    if (canUse) {
                                        restX += d.x
                                        restY += d.y
                                        val sx = (restX / step).toInt()
                                        val sy = (restY / step).toInt()
                                        if (sx != 0 || sy != 0) {
                                            restX -= sx * step
                                            restY -= sy * step
                                            link?.scroll(-sy, -sx)          // the page follows the finger
                                        }
                                    } else {
                                        view = view.pinch(c.position.x, c.position.y, 1f, d.x, d.y)
                                    }
                                }
                            }
                            last = c.position
                            e.changes.forEach { it.consume() }
                        }
                        when {
                            mode == "drag" -> view.nearest(last.x, last.y).let { (x, y) -> link?.release(x, y) }
                            canUse && (mode == "held" || (two && pinched <= slop)) ->
                                view.pointAt(start.x, start.y)?.let { (x, y) -> link?.click(x, y, right = true) }
                        }
                    }
                },
            contentAlignment = Alignment.Center
        ) {
            val w = with(density) { maxOf(view.width, 1f).toDp() }
            val h = with(density) { maxOf(view.height, 1f).toDp() }
            AndroidView(
                factory = { ctx ->
                    TextureView(ctx).apply {
                        surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                            override fun onSurfaceTextureAvailable(t: SurfaceTexture, w: Int, h: Int) {
                                this@ScreenActivity.screenTexture = t
                                if (unlocked) connect()
                            }

                            override fun onSurfaceTextureSizeChanged(t: SurfaceTexture, w: Int, h: Int) = Unit
                            override fun onSurfaceTextureUpdated(t: SurfaceTexture) = Unit
                            override fun onSurfaceTextureDestroyed(t: SurfaceTexture): Boolean {
                                this@ScreenActivity.screenTexture = null
                                end()
                                return true
                            }
                        }
                    }
                },
                modifier = Modifier.requiredSize(w, h).graphicsLayer {
                    scaleX = view.zoom
                    scaleY = view.zoom
                    translationX = view.dx
                    translationY = view.dy
                }
            )
            // Nothing yet, or over: no old picture stays up. (Not alpha on the picture: a view that is not drawn gets no surface)
            if (!seen || state is ScreenState.Ended) Box(Modifier.fillMaxSize().background(Color.Black))
        }
    }

    @Composable
    private fun androidx.compose.foundation.layout.BoxScope.Notice(title: String, text: String, again: String, onAgain: () -> Unit) {
        Panel(
            color = ObuntuSurface, contentColor = ObuntuText, shape = RoundedCornerShape(16.dp),
            modifier = Modifier.align(Alignment.Center).padding(20.dp).widthIn(max = 420.dp)
        ) {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Text(title, style = MaterialTheme.typography.titleLarge, textAlign = TextAlign.Center)
                Text(text, color = ObuntuMuted, textAlign = TextAlign.Center)
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedButton(onClick = { finish() }) { Text("Close") }
                    Button(onClick = onAgain) { Text(again) }
                }
            }
        }
    }

    @Composable
    private fun BarButton(icon: ImageVector, says: String, modifier: Modifier = Modifier, on: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
        androidx.compose.material3.IconButton(onClick = onClick, enabled = enabled, modifier = modifier.size(48.dp)) {
            Icon(icon, contentDescription = says, tint = when {
                !enabled -> ObuntuMuted.copy(alpha = 0.4f)
                on -> MaterialTheme.colorScheme.primary
                else -> ObuntuText
            })
        }
    }

    @Composable
    private fun Buttons(state: ScreenState, control: Boolean, wide: Boolean, typing: Boolean, onHide: () -> Unit) {
        var menu by remember { mutableStateOf(false) }
        Row(
            Modifier.fillMaxWidth().background(ObuntuSurface).padding(horizontal = 4.dp),
            horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically
        ) {
            BarButton(Icons.Outlined.Close, "Stop seeing this screen") { finish() }
            if (control) {
                BarButton(Icons.Outlined.Keyboard, if (typing) "Hide the keyboard" else "Type", on = typing) { keyboard.show(!typing) }
                BarButton(Icons.Outlined.Apps, "Open apps") { link?.action("apps") }
                BarButton(Icons.Outlined.GridView, "See every window") { link?.action("overview") }
                BarButton(Icons.AutoMirrored.Outlined.KeyboardArrowLeft, "Previous workspace") { link?.action("previous") }
                BarButton(Icons.AutoMirrored.Outlined.KeyboardArrowRight, "Next workspace") { link?.action("next") }
            } else if (state is ScreenState.Showing) {
                Text("Watching only", color = ObuntuMuted, style = MaterialTheme.typography.bodyMedium)
            }
            Box {
                BarButton(Icons.Outlined.MoreVert, "More") { menu = true }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    if (control) {
                        DropdownMenuItem(text = { Text("Close the window in front") }, onClick = { menu = false; link?.action("close") })
                        HorizontalDivider()
                    }
                    listOf("auto" to "Best for this connection", "sharp" to "Sharpest", "balanced" to "Balanced", "saver" to "Save data").forEach { (id, name) ->
                        DropdownMenuItem(
                            text = { Text(name, color = if (quality == id) MaterialTheme.colorScheme.primary else ObuntuText) },
                            onClick = { menu = false; choose(id) }
                        )
                    }
                    if (wide) {
                        HorizontalDivider()
                        DropdownMenuItem(
                            text = { Text("Hide these buttons") },
                            leadingIcon = { Icon(Icons.Outlined.Fullscreen, null) },
                            onClick = { menu = false; onHide() }
                        )
                    }
                }
            }
        }
    }

    /** The keys a phone's keyboard does not have. Ctrl and Alt stay down for the next key. */
    @Composable
    private fun KeyRow() {
        Row(Modifier.fillMaxWidth().background(ObuntuSurface).horizontalScroll(rememberScrollState())) {
            @Composable
            fun k(label: String, on: Boolean = false, act: () -> Unit) = TextButton(onClick = act, modifier = Modifier.height(44.dp)) {
                Text(label, color = if (on) MaterialTheme.colorScheme.primary else ObuntuText)
            }
            k("Esc") { link?.key("Escape", takeMods()) }
            k("Tab") { link?.key("Tab", takeMods()) }
            k("Ctrl", ctrl) { ctrl = !ctrl }
            k("Alt", alt) { alt = !alt }
            listOf("←" to "Left", "↑" to "Up", "↓" to "Down", "→" to "Right", "Del" to "Delete", "Home" to "Home", "End" to "End").forEach { (t, name) ->
                k(t) { link?.key(name, takeMods()) }
            }
        }
    }

    companion object {
        fun open(from: Context) = from.startActivity(Intent(from, ScreenActivity::class.java))

        internal fun ending(e: ScreenState.Ended): Pair<String, String> = when (e.reason) {
            "locked" -> "The computer is locked" to "Unlock it there, then try again. This phone can't type into the lock screen."
            "stopped" -> "Stopped on the computer" to "Someone pressed Stop on the computer."
            "off" -> "Turned off" to "Seeing this screen was turned off for this phone on the computer."
            "privacy" -> "Not shown" to "The computer could not hide your private windows, so nothing was sent."
            "screen" -> "No picture" to "The computer could not record its screen."
            "replaced" -> "Opened again" to "This phone opened the screen a second time."
            "tampered" -> "Closed for safety" to "Something changed the picture on its way here."
            "message" -> "Could not open" to e.message.ifEmpty { "The computer did not say why." }
            else -> "Can't reach the computer" to "Make sure it is on, and that this phone is on the same Wi-Fi or Tailscale is on."
        }
    }
}
