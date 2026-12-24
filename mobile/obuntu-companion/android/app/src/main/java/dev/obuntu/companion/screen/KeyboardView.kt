package dev.obuntu.companion.screen

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager

/** How a keyboard's edits become plain keys: the word it is still composing is corrected in place with Backspace. */
internal class Composer(private val type: (String) -> Unit, private val backspace: (Int) -> Unit) {
    private var composing = ""

    private fun replaceWith(s: String) {
        val same = composing.commonPrefixWith(s).length
        val gone = composing.codePointCount(same, composing.length)
        if (gone > 0) backspace(gone)
        if (s.length > same) type(s.substring(same))
    }

    fun compose(s: String) {
        replaceWith(s)
        composing = s
    }

    fun commit(s: String) {
        replaceWith(s)
        composing = ""
    }

    fun finish() {
        composing = ""
    }
}

/**
 * Brings up the phone's keyboard for the computer. It holds no text of its own: every letter goes straight to [onText],
 * Backspace, Enter and arrows to [onKey]. The keyboard is told not to suggest or learn from what is typed.
 */
class KeyboardView(context: Context) : View(context) {
    var onText: (String) -> Unit = {}
    var onKey: (String) -> Unit = {}

    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(out: EditorInfo): InputConnection {
        out.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        out.imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_ACTION_NONE
        val composer = Composer(::typed) { n -> repeat(n) { onKey("BackSpace") } }
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence, newCursorPosition: Int): Boolean {
                composer.commit(text.toString())
                return true
            }

            override fun setComposingText(text: CharSequence, newCursorPosition: Int): Boolean {
                composer.compose(text.toString())
                return true
            }

            override fun finishComposingText(): Boolean {
                composer.finish()
                return true
            }

            override fun deleteSurroundingText(before: Int, after: Int): Boolean {
                composer.finish()
                repeat(before.coerceAtMost(200)) { onKey("BackSpace") }
                repeat(after.coerceAtMost(200)) { onKey("Delete") }
                return true
            }

            override fun performEditorAction(action: Int): Boolean {
                onKey("Return")
                return true
            }

            override fun sendKeyEvent(e: KeyEvent): Boolean {
                if (e.action == KeyEvent.ACTION_DOWN) pressed(e)
                return true
            }
        }
    }

    private fun typed(s: String) {
        s.split('\n').forEachIndexed { i, line ->
            if (i > 0) onKey("Return")
            if (line.isNotEmpty()) onText(line)
        }
    }

    private fun pressed(e: KeyEvent): Boolean {
        val name = NAMES[e.keyCode]
        if (name != null) {
            onKey(name)
            return true
        }
        val c = e.unicodeChar
        if (c == 0 || c and android.view.KeyCharacterMap.COMBINING_ACCENT != 0) return false
        onText(String(Character.toChars(c)))
        return true
    }

    /** A keyboard plugged into the phone. */
    override fun onKeyDown(keyCode: Int, e: KeyEvent): Boolean = pressed(e) || super.onKeyDown(keyCode, e)

    fun show(on: Boolean) {
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        if (on) {
            requestFocus()
            imm.showSoftInput(this, 0)
        } else {
            imm.hideSoftInputFromWindow(windowToken, 0)
        }
    }

    private companion object {
        val NAMES = mapOf(
            KeyEvent.KEYCODE_DEL to "BackSpace", KeyEvent.KEYCODE_FORWARD_DEL to "Delete", KeyEvent.KEYCODE_ENTER to "Return",
            KeyEvent.KEYCODE_NUMPAD_ENTER to "Return", KeyEvent.KEYCODE_TAB to "Tab", KeyEvent.KEYCODE_ESCAPE to "Escape",
            KeyEvent.KEYCODE_DPAD_UP to "Up", KeyEvent.KEYCODE_DPAD_DOWN to "Down", KeyEvent.KEYCODE_DPAD_LEFT to "Left",
            KeyEvent.KEYCODE_DPAD_RIGHT to "Right", KeyEvent.KEYCODE_MOVE_HOME to "Home", KeyEvent.KEYCODE_MOVE_END to "End",
            KeyEvent.KEYCODE_PAGE_UP to "Page_Up", KeyEvent.KEYCODE_PAGE_DOWN to "Page_Down"
        )
    }
}
