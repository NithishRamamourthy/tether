package app.tether

import kotlin.math.atan2
import kotlin.math.cos
import kotlin.math.roundToInt
import kotlin.math.sin

/** How Android's words for a pen become those of Windows. */
object Stylus {
    fun bits(near: Boolean, down: Boolean, button: Boolean, eraser: Boolean) =
        (if (near) 1 else 0) or (if (down) 2 else 0) or (if (button) 4 else 0) or (if (eraser) 8 else 0)

    /**
     * Degrees to the right and towards the user. Android has the [tilt] away from upright, and the
     * [orientation]: where the pen points, clockwise from the top of the screen, both in radians.
     */
    fun tilts(tilt: Float, orientation: Float): Pair<Int, Int> {
        val (flat, upright) = sin(tilt) to cos(tilt)
        fun degrees(part: Float) = Math.toDegrees(atan2(part, upright).toDouble()).roundToInt()
        return degrees(sin(-orientation) * flat) to degrees(cos(-orientation) * flat)
    }
}
