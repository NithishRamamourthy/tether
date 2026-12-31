package app.tether

import kotlin.math.abs
import kotlin.math.hypot

/** Where the buttons and sticks of a controller go. */
enum class Route { MENU, BOARD, DESKTOP, GAME }

/** What a button can do on the desktop. The order is kept in the settings, so add at the end. */
enum class Action(val label: String) {
    NONE("Nothing"),
    CLICK("Click, hold to drag"),
    RIGHT_CLICK("Right click"),
    MIDDLE_CLICK("Middle click"),
    DOUBLE_CLICK("Double click"),
    SLOW("Slow pointer while held"),
    KEYBOARD("Keyboard"),
    WINDOWS("Windows key"),
    NEXT("Next window"),
    PREVIOUS("Previous window"),
    OVERVIEW("All windows"),
    SHOW_DESKTOP("Show the desktop"),
    ESC("Esc"),
    ENTER("Enter"),
    TAB("Tab"),
    BACKSPACE("Backspace"),
    UP("Arrow up"),
    DOWN("Arrow down"),
    LEFT("Arrow left"),
    RIGHT("Arrow right"),
    PAGE_UP("Page up"),
    PAGE_DOWN("Page down"),
    BACK("Back, in a browser"),
    COPY("Copy"),
    PASTE("Paste"),
}

/** One controller as mouse and keyboard. Knows nothing of Android, so that it can be tested. */
class Desktop(private val out: Out) {
    interface Out : Trackpad.Out {
        fun key(key: Key, down: Boolean)
        fun keyboard()
    }

    var speed = 1f
    var dead = 0f
    var action: (Int) -> Action = ::usual

    private var held = 0
    private val doing = LinkedHashMap<Int, Action>()
    private var stick = 0f to 0f
    private var scroll = 0f to 0f
    private var restX = 0f
    private var restY = 0f
    private var wheelX = 0f
    private var wheelY = 0f

    /** Alt stays down for a moment, so that pressing again goes one window further. */
    private var altUntil = 0L
    private var repeatAt = 0L

    /** [now] is in milliseconds, as everywhere here. */
    fun pad(state: PadState, controls: Int, now: Long) {
        stick = state.leftX / FULL to -state.leftY / FULL
        scroll = state.rightX / FULL to state.rightY / FULL
        val changed = controls xor held
        held = controls
        for (control in PadState.CONTROLS) {
            if (changed and control == 0) continue
            val down = controls and control != 0
            when {
                // Holding it opens the menu, so it only counts once it is let go of.
                control == PadState.START -> if (!down) {
                    press(control, now)
                    release(control)
                }
                down -> press(control, now)
                else -> release(control)
            }
        }
    }

    private fun press(control: Int, now: Long) {
        val action = action(control)
        doing[control] = action
        if (action != Action.NEXT && action != Action.PREVIOUS && action != Action.SLOW) letGoOfAlt()
        repeatAt = now + REPEAT_AFTER
        when (action) {
            Action.CLICK -> out.button(Trackpad.LEFT, true)
            Action.RIGHT_CLICK -> out.button(Trackpad.RIGHT, true)
            Action.MIDDLE_CLICK -> out.button(Trackpad.MIDDLE, true)
            Action.DOUBLE_CLICK -> repeat(2) {
                out.button(Trackpad.LEFT, true)
                out.button(Trackpad.LEFT, false)
            }
            Action.KEYBOARD -> out.keyboard()
            Action.NEXT, Action.PREVIOUS -> {
                if (altUntil == 0L) out.key(ALT, true)
                altUntil = now + ALT_TIME
                if (action == Action.PREVIOUS) tap(SHIFT, TAB) else tap(TAB)
            }
            Action.OVERVIEW -> tap(WIN, TAB)
            Action.SHOW_DESKTOP -> tap(WIN, Key("D", 0x20))
            Action.BACK -> tap(ALT, KEYS.getValue(Action.LEFT))
            Action.COPY -> tap(CTRL, Key("C", 0x2E))
            Action.PASTE -> tap(CTRL, Key("V", 0x2F))
            else -> KEYS[action]?.let { out.key(it, true) }
        }
    }

    private fun release(control: Int) {
        when (val action = doing.remove(control)) {
            Action.CLICK -> out.button(Trackpad.LEFT, false)
            Action.RIGHT_CLICK -> out.button(Trackpad.RIGHT, false)
            Action.MIDDLE_CLICK -> out.button(Trackpad.MIDDLE, false)
            else -> KEYS[action]?.let { out.key(it, false) }
        }
    }

    private fun tap(vararg keys: Key) {
        keys.forEach { out.key(it, true) }
        keys.reversed().forEach { out.key(it, false) }
    }

    private fun letGoOfAlt() {
        if (altUntil == 0L) return
        altUntil = 0
        out.key(ALT, false)
    }

    /** Moves what the sticks move. [width] is that of the PC's screen. */
    fun tick(now: Long, seconds: Float, width: Int) {
        if (altUntil != 0L && now > altUntil) letGoOfAlt()
        if (now >= repeatAt) {
            // Windows repeats only the keys of a real keyboard.
            val key = doing.values.lastOrNull { it in REPEATING }?.let(KEYS::getValue)
            if (key != null) out.key(key, true)
            repeatAt = now + REPEAT_EVERY
        }
        val (x, y) = beyond(stick, maxOf(dead, LEAST_DEAD))
        val far = hypot(x, y)
        if (far > 0) {
            // Gentle near the middle, to aim, and quick at the edge, to travel.
            val slow = if (Action.SLOW in doing.values) 0.25f else 1f
            val by = (0.18f + 0.82f * far * far) * TRAVEL * speed * slow * seconds * width / 1920
            restX += x * by
            restY += y * by
            val (wholeX, wholeY) = restX.toInt() to restY.toInt()
            restX -= wholeX
            restY -= wholeY
            if (wholeX != 0 || wholeY != 0) out.move(wholeX, wholeY)
        }
        val (sideways, up) = beyond(scroll, maxOf(dead, LEAST_DEAD))
        if (sideways == 0f && up == 0f) {
            wheelX = 0f
            wheelY = 0f
            return
        }
        // Few people push a stick perfectly straight.
        if (abs(up) >= abs(sideways)) {
            wheelY += up * abs(up) * WHEEL * seconds
        } else {
            wheelX += sideways * abs(sideways) * WHEEL * seconds
        }
        if (abs(wheelY) >= WHEEL_STEP) {
            out.wheel(false, wheelY.toInt())
            wheelY -= wheelY.toInt()
        }
        if (abs(wheelX) >= WHEEL_STEP) {
            out.wheel(true, wheelX.toInt())
            wheelX -= wheelX.toInt()
        }
    }

    /** Lets go of everything, without doing what letting go would do. */
    fun cancel() {
        doing.keys.toList().forEach(::release)
        letGoOfAlt()
        held = 0
        stick = 0f to 0f
        scroll = 0f to 0f
    }

    companion object {
        private const val FULL = 32767f
        private const val LEAST_DEAD = 0.12f
        private const val TRAVEL = 1700f
        private const val WHEEL = 2200f
        private const val WHEEL_STEP = 30f
        private const val ALT_TIME = 900L
        private const val REPEAT_AFTER = 400L
        private const val REPEAT_EVERY = 45L
        private val CTRL = Key("Ctrl", 0x1D)
        private val ALT = Key("Alt", 0x38)
        private val SHIFT = Key("Shift", 0x2A)
        private val WIN = Key("Win", 0x5B, true)
        private val TAB = Key("Tab", 0x0F)
        private val KEYS = mapOf(
            Action.WINDOWS to WIN,
            Action.ESC to Key("Esc", 0x01),
            Action.ENTER to Key("Enter", 0x1C),
            Action.TAB to TAB,
            Action.BACKSPACE to Key("Backspace", 0x0E),
            Action.UP to Key("↑", 0x48, true),
            Action.DOWN to Key("↓", 0x50, true),
            Action.LEFT to Key("←", 0x4B, true),
            Action.RIGHT to Key("→", 0x4D, true),
            Action.PAGE_UP to Key("PgUp", 0x49, true),
            Action.PAGE_DOWN to Key("PgDn", 0x51, true),
        )
        private val REPEATING = setOf(
            Action.TAB, Action.BACKSPACE, Action.UP, Action.DOWN, Action.LEFT, Action.RIGHT,
            Action.PAGE_UP, Action.PAGE_DOWN,
        )

        fun usual(control: Int) = when (control) {
            PadState.A -> Action.CLICK
            PadState.B -> Action.RIGHT_CLICK
            PadState.X -> Action.KEYBOARD
            PadState.Y -> Action.WINDOWS
            PadState.LB -> Action.PREVIOUS
            PadState.RB -> Action.NEXT
            PadState.LT -> Action.SLOW
            PadState.RT -> Action.DOUBLE_CLICK
            PadState.R3 -> Action.MIDDLE_CLICK
            PadState.BACK -> Action.ESC
            PadState.START -> Action.ENTER
            PadState.UP -> Action.UP
            PadState.DOWN -> Action.DOWN
            PadState.LEFT -> Action.LEFT
            PadState.RIGHT -> Action.RIGHT
            else -> Action.NONE
        }

        /** The part of a stick's way that lies beyond the dead zone, stretched to all of it. */
        fun beyond(stick: Pair<Float, Float>, dead: Float): Pair<Float, Float> {
            val far = hypot(stick.first, stick.second)
            if (far <= dead) return 0f to 0f
            val by = minOf((far - dead) / (1 - dead), 1f) / far
            return stick.first * by to stick.second * by
        }
    }
}

/**
 * What a game gets to see. [task] says which button each one stands for, and [ignored] are those
 * that were pressed for something else and are still down.
 */
fun forGame(from: PadState, ignored: Int, dead: Float, task: (Int) -> Int): PadState {
    val to = PadState()
    val held = from.held and ignored.inv()
    to.buttons = held and (PadState.GUIDE or PadState.TOUCHPAD)
    for (control in PadState.CONTROLS) {
        val target = task(control)
        // Triggers keep how far they are pressed, as long as they stay triggers.
        val pressed = when {
            ignored and control != 0 -> 0
            control == PadState.LT -> from.leftTrigger
            control == PadState.RT -> from.rightTrigger
            held and control != 0 -> 255
            else -> 0
        }
        when (target) {
            PadState.LT -> to.leftTrigger = maxOf(to.leftTrigger, pressed)
            PadState.RT -> to.rightTrigger = maxOf(to.rightTrigger, pressed)
            else -> if (held and control != 0) to.buttons = to.buttons or target
        }
    }
    if (dead == 0f) {
        to.leftX = from.leftX
        to.leftY = from.leftY
        to.rightX = from.rightX
        to.rightY = from.rightY
    } else {
        val full = 32767f
        val left = Desktop.beyond(from.leftX / full to -from.leftY / full, dead)
        val right = Desktop.beyond(from.rightX / full to -from.rightY / full, dead)
        to.stick(false, left.first, left.second)
        to.stick(true, right.first, right.second)
    }
    return to
}
