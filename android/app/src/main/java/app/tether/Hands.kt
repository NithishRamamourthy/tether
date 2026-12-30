package app.tether

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.AccessibilityServiceInfo
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.GestureDescription.StrokeDescription
import android.content.Context
import android.content.res.Configuration
import android.graphics.Path
import android.hardware.display.DisplayManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Bundle
import android.util.DisplayMetrics
import android.view.Display
import android.view.KeyEvent
import android.view.View
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** One piece of a touch, from one place to another. */
data class Piece(val from: Pair<Int, Int>, val to: Pair<Int, Int>, val first: Boolean, val last: Boolean, val millis: Long)

/**
 * Makes pieces of a touch from what the mouse does. Android takes one piece after the other, so what
 * comes in the meantime waits here, and of many moves only the last place counts.
 */
class Touch {
    private sealed interface Step
    private data class Down(val at: Pair<Int, Int>) : Step
    private data class Move(val to: Pair<Int, Int>, val millis: Long) : Step
    private data object Up : Step

    private val waiting = ArrayDeque<Step>()

    /** Where the finger is, for Android and for the end of the queue. */
    private var at: Pair<Int, Int>? = null
    private var down = false

    fun down(place: Pair<Int, Int>) {
        up()
        // Somebody who clicks like mad is not worth a queue without end.
        if (waiting.size > 40) return
        down = true
        waiting += Down(place)
    }

    fun move(place: Pair<Int, Int>, millis: Long = 15) {
        if (!down) return
        if (waiting.lastOrNull() is Move) waiting.removeLast()
        waiting += Move(place, millis)
    }

    fun up() {
        if (down) waiting += Up
        down = false
    }

    /** A short stroke that ends slowly, so that the page does not fly on. */
    fun swipe(from: Pair<Int, Int>, to: Pair<Int, Int>) {
        // The finger is in use, or the wheel turns faster than a finger could.
        if (down || waiting.size > 6) return
        down(from)
        waiting += Move(to, 80)
        waiting += Move(to, 40)
        up()
    }

    /** What to do now, or null. Not before the one before has ended. */
    fun next(): Piece? {
        val step = waiting.removeFirstOrNull() ?: return null
        val from = at
        return when (step) {
            is Down -> Piece(step.at, step.at, true, false, 10).also { at = step.at }
            is Move -> if (from == null) next() else Piece(from, step.to, false, false, step.millis).also { at = step.to }
            Up -> if (from == null) next() else Piece(from, from, false, true, 10).also { at = null }
        }
    }

    /** Android has ended the touch: somebody touches the phone itself. */
    fun cancelled() {
        at = null
        // Up to the next touch there is nothing to go on with.
        while (waiting.isNotEmpty() && waiting.first() !is Down) waiting.removeFirst()
        if (waiting.isEmpty()) down = false
    }
}

/** The whole screen, with its bars. */
@Suppress("DEPRECATION")
fun screenOf(context: Context) = DisplayMetrics().also {
    // There is no other way on Android 10, and the newer one says the same.
    context.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealMetrics(it)
}

/**
 * The hands of another device on this one: an accessibility service, which the user turns on in
 * Android's settings. It works only for a paired device that the user allows, which Rust checks.
 * It reads nothing of the screen. On Android 12 and older it needs the field in which is typed.
 */
class Hands : AccessibilityService() {
    private val touch = Touch()

    /** The last stroke, which the next one goes on with. Null while the finger is up. */
    private var stroke: StrokeDescription? = null
    private var busy = false
    private val pointer by lazy { GuestPointer(this) }
    private val hearing by lazy {
        applicationContext.getSystemService(WifiManager::class.java).createMulticastLock("tether:hands")
    }

    override fun onServiceConnected() {
        // Only then may it type, on the Androids that know this.
        if (Build.VERSION.SDK_INT >= 33) {
            serviceInfo = serviceInfo.apply { flags = flags or AccessibilityServiceInfo.FLAG_INPUT_METHOD_EDITOR }
        }
        running = this
        // After a restart of the device nobody else does it.
        Model.start(this)
        // A TV is found also while another app is in front.
        if (Model.tv) hearing.acquire()
        measure()
        Model.announce()
    }

    private fun measure() = screenOf(this).let { Core.hands(it.widthPixels, it.heightPixels) }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        measure()
        pointer.turned()
    }

    override fun onDestroy() {
        if (running == this) {
            running = null
            pointer.hide()
            if (hearing.isHeld) hearing.release()
            Core.hands(0, 0)
            Model.announce()
        }
        super.onDestroy()
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    /** One of the news `hand`, in the words of `others.rs`. */
    fun take(words: List<String>) {
        fun at() = place(words[1].toInt(), words[2].toInt())
        when (words[0]) {
            "point" -> return at().let { (x, y) -> pointer.show(x, y) }
            "hide" -> return pointer.hide()
            "down" -> touch.down(at())
            "move" -> touch.move(at())
            "up" -> touch.up()
            "scroll" -> scroll(at(), words[3].toInt(), words[4] == "across")
            "text" -> type(words[1])
            "key" -> press(words[1])
            "do" -> when (words[1]) {
                "back" -> performGlobalAction(GLOBAL_ACTION_BACK)
                "home" -> performGlobalAction(GLOBAL_ACTION_HOME)
                "recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            }
        }
        go()
    }

    /** 65535 is the right or bottom edge. */
    private fun place(x: Int, y: Int): Pair<Int, Int> {
        val screen = screenOf(this)
        fun on(length: Int, part: Int) = (part.toLong() * (length - 1) / 65535).toInt().coerceIn(0, length - 1)
        return on(screen.widthPixels, x) to on(screen.heightPixels, y)
    }

    private fun scroll(at: Pair<Int, Int>, by: Int, across: Boolean) {
        val screen = screenOf(this)
        val (x, y) = at
        // One notch is about a tenth of the screen. Up on the wheel pulls the page down.
        val far = by.coerceIn(-480, 480)
        val to = if (across) {
            (x - screen.widthPixels * far / 1200).coerceIn(0, screen.widthPixels - 1) to y
        } else {
            x to (y + screen.heightPixels * far / 1200).coerceIn(0, screen.heightPixels - 1)
        }
        touch.swipe(at, to)
    }

    private fun go() {
        if (busy) return
        val piece = touch.next() ?: return
        val path = Path().apply {
            moveTo(piece.from.first.toFloat(), piece.from.second.toFloat())
            if (piece.to != piece.from) lineTo(piece.to.first.toFloat(), piece.to.second.toFloat())
        }
        val before = stroke
        val new = when {
            piece.first -> StrokeDescription(path, 0, piece.millis, true)
            before != null -> before.continueStroke(path, 0, piece.millis, !piece.last)
            else -> return cancelled()
        }
        stroke = if (piece.last) null else new
        busy = true
        val callback = object : GestureResultCallback() {
            override fun onCompleted(gesture: GestureDescription?) {
                busy = false
                go()
            }

            override fun onCancelled(gesture: GestureDescription?) = cancelled()
        }
        if (!dispatchGesture(GestureDescription.Builder().addStroke(new).build(), callback, null)) cancelled()
    }

    private fun cancelled() {
        busy = false
        stroke = null
        touch.cancelled()
        go()
    }

    private fun type(text: String) {
        if (Build.VERSION.SDK_INT >= 33) {
            inputMethod?.currentInputConnection?.commitText(text, 1, null)
        } else {
            change { old, from, to -> old.replaceRange(from, to, text) to from + text.length }
        }
    }

    private fun press(key: String) {
        val code = CODES[key] ?: return
        if (Build.VERSION.SDK_INT >= 33) {
            val connection = inputMethod?.currentInputConnection
            if (connection == null) {
                // Nobody types, so the arrows go through the page, as on the remote of a television.
                STEPS[key]?.let(::performGlobalAction)
                return
            }
            for (action in listOf(KeyEvent.ACTION_DOWN, KeyEvent.ACTION_UP)) connection.sendKeyEvent(KeyEvent(action, code))
            return
        }
        if (field() == null) return step(key)
        when (key) {
            "erase" -> change { old, from, to ->
                val start = if (from < to || from == 0) from else old.offsetByCodePoints(from, -1)
                old.removeRange(start, to) to start
            }
            "enter" -> if (Build.VERSION.SDK_INT >= 30) {
                field()?.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
            }
        }
    }

    /** The way through a page before Android 13, from one thing that can be chosen to the next. */
    private fun step(key: String) {
        val now = findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: rootInActiveWindow ?: return
        val way = when (key) {
            "enter" -> return Unit.also { now.performAction(AccessibilityNodeInfo.ACTION_CLICK) }
            "up" -> View.FOCUS_UP
            "down" -> View.FOCUS_DOWN
            "left" -> View.FOCUS_LEFT
            "right" -> View.FOCUS_RIGHT
            else -> return
        }
        now.focusSearch(way)?.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
    }

    private fun field() = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)?.takeIf { it.isEditable }

    /** The only way to type before Android 13: gives the whole field a new text. */
    private fun change(how: (old: String, from: Int, to: Int) -> Pair<String, Int>) {
        val field = field() ?: return
        // What a password field shows are dots, and they would replace the password.
        if (field.isPassword) return
        val old = if (field.isShowingHintText) "" else field.text?.toString().orEmpty()
        val ends = listOf(field.textSelectionStart, field.textSelectionEnd).map { if (it in 0..old.length) it else old.length }
        val (text, cursor) = how(old, ends.min(), ends.max())
        val set = Bundle().apply { putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text) }
        if (!field.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, set)) return
        val place = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, cursor)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, cursor)
        }
        field.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, place)
    }

    companion object {
        /** Null as long as the user has not turned it on. */
        var running by mutableStateOf<Hands?>(null)
            private set

        private val STEPS = if (Build.VERSION.SDK_INT < 33) emptyMap() else mapOf(
            "enter" to GLOBAL_ACTION_DPAD_CENTER,
            "up" to GLOBAL_ACTION_DPAD_UP,
            "down" to GLOBAL_ACTION_DPAD_DOWN,
            "left" to GLOBAL_ACTION_DPAD_LEFT,
            "right" to GLOBAL_ACTION_DPAD_RIGHT,
        )

        private val CODES = mapOf(
            "enter" to KeyEvent.KEYCODE_ENTER,
            "erase" to KeyEvent.KEYCODE_DEL,
            "delete" to KeyEvent.KEYCODE_FORWARD_DEL,
            "tab" to KeyEvent.KEYCODE_TAB,
            "up" to KeyEvent.KEYCODE_DPAD_UP,
            "down" to KeyEvent.KEYCODE_DPAD_DOWN,
            "left" to KeyEvent.KEYCODE_DPAD_LEFT,
            "right" to KeyEvent.KEYCODE_DPAD_RIGHT,
            "start" to KeyEvent.KEYCODE_MOVE_HOME,
            "end" to KeyEvent.KEYCODE_MOVE_END,
        )
    }
}
