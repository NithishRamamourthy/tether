package app.tether

import android.content.Context
import android.text.Editable
import android.text.InputType
import android.text.Selection
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** What has to be sent so that a text field with [old] in it has [new]. */
data class Edit(val backspaces: Int, val text: String)

fun edit(old: String, new: String): Edit {
    var same = old.commonPrefixWith(new).length
    // Never cut a character in two.
    if (same > 0 && old[same - 1].isHighSurrogate()) same--
    return Edit(old.codePointCount(same, old.length), new.substring(same))
}

/** A key by its place on the keyboard, as PCs number them. */
data class Key(val name: String, val scan: Int, val extended: Boolean = false)

object Keyboard {
    val BACKSPACE = Key("Backspace", 0x0E)
    val held = listOf(
        Key("Ctrl", 0x1D),
        Key("Alt", 0x38),
        Key("Shift", 0x2A),
        Key("Win", 0x5B, true),
    )
    val others = listOf(
        Key("←", 0x4B, true),
        Key("↑", 0x48, true),
        Key("↓", 0x50, true),
        Key("→", 0x4D, true),
        Key("Del", 0x53, true),
        Key("Home", 0x47, true),
        Key("End", 0x4F, true),
        Key("PgUp", 0x49, true),
        Key("PgDn", 0x51, true),
    ) + (1..10).map { Key("F$it", 0x3A + it) } + Key("F11", 0x57) + Key("F12", 0x58)
    val first = listOf(Key("Esc", 0x01), Key("Tab", 0x0F))
    val ENTER = Key("Enter", 0x1C)

    /** Keys that stay down until the next other key. */
    var waiting by mutableStateOf(setOf<Key>())
        private set

    /** The PC's text cursor may have moved, or the text may have changed. */
    var onMoved: () -> Unit = {}

    /** The first tap holds the key for the next one. The second presses it alone. */
    fun hold(key: Key) {
        if (key in waiting) {
            waiting = waiting - key
            press(key)
        } else {
            waiting = waiting + key
        }
    }

    fun press(key: Key) {
        with {
            Core.key(key.scan, key.extended, true)
            Core.key(key.scan, key.extended, false)
        }
        if (key != BACKSPACE) onMoved()
    }

    fun type(text: String) {
        if (text.isEmpty()) return
        // Shift alone changes nothing about text that is typed already.
        val shortcut = waiting.any { it.name != "Shift" }
        if (!shortcut) return Core.text(text, false)
        with { Core.text(text, true) }
        onMoved()
    }

    fun letGo() {
        waiting = emptySet()
    }

    private fun with(work: () -> Unit) {
        val keys = waiting.toList()
        waiting = emptySet()
        keys.forEach { Core.key(it.scan, it.extended, true) }
        work()
        keys.asReversed().forEach { Core.key(it.scan, it.extended, false) }
    }

    /** Linux numbers the keys of the main block as PCs do, and the others in its own way. */
    fun ofLinux(code: Int): Key? = when (code) {
        in 1..83, 86, 87, 88 -> Key("", code)
        96 -> Key("", 0x1C, true)
        97 -> Key("", 0x1D, true)
        98 -> Key("", 0x35, true)
        99 -> Key("", 0x37, true)
        100 -> Key("", 0x38, true)
        in 102..111 -> Key(
            "",
            intArrayOf(0x47, 0x48, 0x49, 0x4B, 0x4D, 0x4F, 0x50, 0x51, 0x52, 0x53)[code - 102],
            true,
        )
        125 -> Key("", 0x5B, true)
        126 -> Key("", 0x5C, true)
        127 -> Key("", 0x5D, true)
        else -> null
    }
}

/**
 * Where Android's keyboard types into. It keeps the text of the current line, because keyboards
 * go back to correct words, and sends what changes.
 */
class TypingView(context: Context) : View(context) {
    private var connection: Connection? = null

    init {
        // Later, because the keyboard may be in the middle of telling us something.
        Keyboard.onMoved = { post(::startAnew) }
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(info: EditorInfo): InputConnection {
        info.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_AUTO_CORRECT or
            InputType.TYPE_TEXT_FLAG_CAP_SENTENCES or InputType.TYPE_TEXT_FLAG_MULTI_LINE
        // What is typed here may be a password, so the keyboard must not learn from it.
        info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING or EditorInfo.IME_ACTION_NONE
        return Connection().also { connection = it }
    }

    fun show() {
        isFocusable = true
        isFocusableInTouchMode = true
        requestFocus()
        manager().showSoftInput(this, 0)
    }

    fun hide() {
        manager().hideSoftInputFromWindow(windowToken, 0)
        isFocusable = false
    }

    /** The PC's text cursor may be elsewhere now, so what was typed before no longer counts. */
    fun startAnew() {
        if (connection?.clear() == true) manager().restartInput(this)
    }

    private fun manager() = context.getSystemService(InputMethodManager::class.java)

    private inner class Connection : BaseInputConnection(this@TypingView, true) {
        private var sent = ""
        private var batches = 0
        private val text: Editable get() = editable!!

        fun clear(): Boolean {
            val any = text.isNotEmpty()
            text.clear()
            sent = ""
            return any
        }

        private fun send() {
            if (batches > 0) return
            val now = text.toString()
            val edit = edit(sent, now)
            sent = now
            repeat(edit.backspaces) { Keyboard.press(Keyboard.BACKSPACE) }
            Keyboard.type(edit.text)
            // The line is done, and the PC may have moved on.
            if (now.endsWith('\n') || now.length > LONGEST) startAnew()
        }

        override fun beginBatchEdit(): Boolean {
            batches++
            return super.beginBatchEdit()
        }

        override fun endBatchEdit(): Boolean {
            batches = maxOf(0, batches - 1)
            send()
            return super.endBatchEdit()
        }

        override fun commitText(new: CharSequence, position: Int): Boolean {
            toEnd()
            return super.commitText(new, position).also { send() }
        }

        override fun setComposingText(new: CharSequence, position: Int): Boolean {
            toEnd()
            return super.setComposingText(new, position).also { send() }
        }

        override fun deleteSurroundingText(before: Int, after: Int): Boolean {
            val missing = before - Selection.getSelectionStart(text).coerceAtLeast(0)
            val done = super.deleteSurroundingText(before, after)
            send()
            // There is more on the PC than we know of.
            repeat(missing.coerceIn(0, LONGEST)) { Keyboard.press(Keyboard.BACKSPACE) }
            return done
        }

        override fun deleteSurroundingTextInCodePoints(before: Int, after: Int): Boolean {
            val known = text.toString().codePointCount(0, text.length)
            val done = super.deleteSurroundingTextInCodePoints(minOf(before, known), after)
            send()
            repeat((before - known).coerceIn(0, LONGEST)) { Keyboard.press(Keyboard.BACKSPACE) }
            return done
        }

        override fun performEditorAction(action: Int): Boolean {
            Keyboard.type("\n")
            startAnew()
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action != KeyEvent.ACTION_DOWN) return true
            when (event.keyCode) {
                KeyEvent.KEYCODE_DEL -> if (text.isEmpty()) {
                    Keyboard.press(Keyboard.BACKSPACE)
                } else {
                    deleteSurroundingTextInCodePoints(1, 0)
                }
                KeyEvent.KEYCODE_ENTER -> performEditorAction(0)
                else -> {
                    val c = event.unicodeChar
                    if (c != 0) commitText(String(Character.toChars(c)), 1)
                }
            }
            return true
        }

        /** The cursor on the PC is always behind what was typed last. */
        private fun toEnd() {
            if (getComposingSpanStart(text) < 0) Selection.setSelection(text, text.length)
        }
    }

    private companion object {
        const val LONGEST = 400
    }
}
