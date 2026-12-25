package app.tether

import kotlin.math.hypot

/** A finger that touches the PC's screen itself. Tap to click, drag to drag, two fingers scroll. */
class Direct(private val out: Out, private val density: Float) {
    interface Out : Trackpad.Out {
        /** Moves the mouse to a place on this screen. */
        fun point(x: Float, y: Float)
    }

    private val fingers = LinkedHashMap<Int, Pair<Float, Float>>()
    private var began = Triple(0f, 0f, 0L)
    private var most = 0
    private var moving = false
    private var dragging = false
    private var rest = 0f

    fun down(id: Int, x: Float, y: Float, time: Long) {
        if (fingers.isEmpty()) {
            began = Triple(x, y, time)
            most = 0
            moving = false
            rest = 0f
        }
        fingers[id] = x to y
        most = maxOf(most, fingers.size)
    }

    fun move(id: Int, x: Float, y: Float) {
        val (_, oldY) = fingers[id] ?: return
        fingers[id] = x to y
        if (!moving) {
            if (hypot(x - began.first, y - began.second) < SLOP * density) return
            moving = true
            if (most == 1) {
                out.point(began.first, began.second)
                out.button(Trackpad.LEFT, true)
                dragging = true
            }
        }
        if (dragging) {
            if (id == fingers.keys.first()) out.point(x, y)
        } else {
            rest += (y - oldY) / density * WHEEL / fingers.size
            val whole = rest.toInt() / STEP * STEP
            if (whole != 0) out.wheel(false, whole)
            rest -= whole
        }
    }

    fun up(id: Int, time: Long) {
        fingers.remove(id) ?: return
        if (fingers.isNotEmpty()) return
        if (dragging) {
            out.button(Trackpad.LEFT, false)
        } else if (!moving) {
            val right = most == 2 || time - began.third > LONG
            val button = if (right) Trackpad.RIGHT else Trackpad.LEFT
            out.point(began.first, began.second)
            out.button(button, true)
            out.button(button, false)
        }
        dragging = false
    }

    fun cancel() {
        if (dragging) out.button(Trackpad.LEFT, false)
        dragging = false
        fingers.clear()
    }

    private companion object {
        const val SLOP = 10f
        const val WHEEL = 4f
        const val STEP = 15
        const val LONG = 450L
    }
}
