package dev.obuntu.companion.ui

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Typography
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.sp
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
    // Material fills these in with its own purple unless they are set: selected tab, chips, sheets, dialogs
    primaryContainer = Color(0xFF134E4A),
    onPrimaryContainer = ObuntuText,
    secondaryContainer = Color(0xFF1F3B39),
    onSecondaryContainer = ObuntuAccent,
    tertiary = ObuntuAccent,
    surfaceTint = ObuntuSurface,
    surfaceContainerLowest = ObuntuBg,
    surfaceContainerLow = ObuntuSurface,
    surfaceContainer = ObuntuSurface,
    surfaceContainerHigh = ObuntuSurfaceAlt,
    surfaceContainerHighest = ObuntuSurfaceAlt,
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

// Compact, readable type: the Material defaults are too large on a phone (the main button fell off the screen)
private val ObuntuType = Typography().let { d ->
    d.copy(
        headlineMedium = d.headlineMedium.copy(fontSize = 26.sp, lineHeight = 32.sp),
        headlineSmall = d.headlineSmall.copy(fontSize = 22.sp, lineHeight = 28.sp),
        titleLarge = d.titleLarge.copy(fontSize = 20.sp, lineHeight = 26.sp),
        titleMedium = d.titleMedium.copy(fontSize = 16.sp, lineHeight = 22.sp),
        bodyLarge = d.bodyLarge.copy(fontSize = 16.sp, lineHeight = 22.sp),
        bodyMedium = d.bodyMedium.copy(fontSize = 14.sp, lineHeight = 20.sp),
        bodySmall = d.bodySmall.copy(fontSize = 12.sp, lineHeight = 16.sp)
    )
}

@Composable
fun ObuntuCompanionTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = ObuntuDarkScheme, typography = ObuntuType) {
        // Every screen sits on a themed surface, so text that sets no colour is light on dark (it was black on black)
        Surface(modifier = Modifier.fillMaxSize(), color = ObuntuBg, contentColor = ObuntuText) {
            content()
        }
    }
}
