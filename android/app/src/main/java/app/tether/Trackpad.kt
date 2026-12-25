package app.tether

import kotlin.math.abs
import kotlin.math.hypot

/** Turns fingers into mouse movements. Knows nothing of Android, so that it can be tested. */
class Trackpad(private val out: Out, private val density: Float) {
    interface Out {
        fun move(dx: Int, dy: Int)
        fun button(button: Int, down: Boolean)
        fun wheel(horizontal: Boolean, delta: Int)
    }

    var speed = 1f

    private class Finger(var x: Float, var y: Float)

    private val fingers = LinkedHashMap<Int, Finger>()
    private var most = 0
    private var began = 0L
    private var travelled = 0f
    private var moving = false

    /** When the last tap ended. A touch soon after it drags. */
    private var tapped = NEVER
    private var mayDrag = false
    private var dragging = false
    private var restX = 0f
    private var restY = 0f
    private var wheelX = 0f
    private var wheelY = 0f

    fun down(id: Int, x: Float, y: Float, time: Long) {
        if (fingers.isEmpty()) {
            began = time
            most = 0
            travelled = 0f
            moving = false
            mayDrag = time - tapped < TAP_TIME
            restX = 0f
            restY = 0f
            wheelX = 0f
            wheelY = 0f
        }
        fingers[id] = Finger(x, y)
        most = maxOf(most, fingers.size)
    }

    fun move(id: Int, x: Float, y: Float) {
        val finger = fingers[id] ?: return
        val dx = (x - finger.x) / density
        val dy = (y - finger.y) / density
        finger.x = x
        finger.y = y
        travelled += hypot(dx, dy)
        if (!moving) {
            // A tap never stays perfectly still.
            if (travelled < SLOP) return
            moving = true
            if (mayDrag && most == 1) {
                dragging = true
                out.button(LEFT, true)
            }
        }
        if (fingers.size >= 2) {
            scroll(dx / fingers.size, dy / fingers.size)
        } else if (most == 1 || dragging) {
            // Slow fingers aim, fast ones travel.
            val gain = speed * (1.1f + minOf(hypot(dx, dy) / 6f, 2.2f))
            restX += dx * gain
            restY += dy * gain
            val (wholeX, wholeY) = restX.toInt() to restY.toInt()
            restX -= wholeX
            restY -= wholeY
            if (wholeX != 0 || wholeY != 0) out.move(wholeX, wholeY)
        }
    }

    /** The page follows the fingers. */
    private fun scroll(dx: Float, dy: Float) {
        wheelX -= dx * WHEEL
        wheelY += dy * WHEEL
        // Many programs only understand steps that are not too small.
        if (abs(wheelY) >= WHEEL_STEP) {
            out.wheel(false, wheelY.toInt())
            wheelY -= wheelY.toInt()
        }
        if (abs(wheelX) >= WHEEL_STEP) {
            out.wheel(true, wheelX.toInt())
            wheelX -= wheelX.toInt()
        }
    }

    fun up(id: Int, time: Long) {
        fingers.remove(id) ?: return
        if (fingers.isNotEmpty()) return
        if (dragging) {
            dragging = false
            out.button(LEFT, false)
        } else if (!moving && time - began < TAP_TIME) {
            val button = when (most) {
                1 -> LEFT
                2 -> RIGHT
                else -> MIDDLE
            }
            out.button(button, true)
            out.button(button, false)
            if (most == 1) {
                tapped = time
                return
            }
        }
        tapped = NEVER
    }

    /** The touch is something else already, such as a press of the whole pad. */
    fun noTap() {
        if (fingers.isNotEmpty() && !dragging) {
            moving = true
            mayDrag = false
        }
    }

    /** Android took the fingers away. */
    fun cancel() {
        if (dragging) out.button(LEFT, false)
        dragging = false
        fingers.clear()
        tapped = NEVER
    }

    companion object {
        const val LEFT = 1
        const val RIGHT = 2
        const val MIDDLE = 3
        private const val TAP_TIME = 250L
        private const val SLOP = 6f
        private const val WHEEL = 4f
        private const val WHEEL_STEP = 15f
        private const val NEVER = -1_000_000L
    }
}
