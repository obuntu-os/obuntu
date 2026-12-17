package dev.obuntu.companion.ui

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color

val ObuntuBg = Color(0xFF0B0B0C)
val ObuntuSurface = Color(0xFF151517)
val ObuntuSurfaceAlt = Color(0xFF1E1E22)
val ObuntuBorder = Color(0xFF2A2A2E)
val ObuntuText = Color(0xFFECECEE)
val ObuntuMuted = Color(0xFF8D8D94)
val ObuntuAccent = Color(0xFF5EEAD4)
val ObuntuDanger = Color(0xFFF87171)
val ObuntuWarn = Color(0xFFFBBF24)
val ObuntuOk = Color(0xFF4ADE80)

private val ObuntuDarkScheme = darkColorScheme(
    primary = ObuntuAccent,
    onPrimary = Color(0xFF082F29),
    secondary = Color(0xFF93C5FD),
    background = ObuntuBg,
    onBackground = ObuntuText,
    surface = ObuntuSurface,
    onSurface = ObuntuText,
    surfaceVariant = ObuntuSurfaceAlt,
    onSurfaceVariant = ObuntuMuted,
    outline = ObuntuBorder,
    error = ObuntuDanger,
    onError = Color(0xFF2B0A0A)
)

@Composable
fun ObuntuCompanionTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = ObuntuDarkScheme,
        content = content
    )
}
