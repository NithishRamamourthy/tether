package app.tether

/** How closely the picture is looked at. Knows nothing of Android, so that it can be tested. */
class Zoom {
    var scale = 1f
        private set

    /** The place in the picture that is in the middle of the room for it, from 0 to 1. */
    private var x = 0.5f
    private var y = 0.5f

    val on get() = scale > 1f

    /** Where a picture that is [length] long begins, between [start] and [end]. */
    private fun place(start: Float, end: Float, length: Float, middle: Float) =
        if (length <= end - start) (start + end - length) / 2 else ((start + end) / 2 - middle * length).coerceIn(end - length, start)

    fun left(start: Float, end: Float, width: Float) = place(start, end, width * scale, x)

    fun top(start: Float, end: Float, height: Float) = place(start, end, height * scale, y)

    /**
     * Gets closer by [factor], so that the place [toX], [toY] of the picture ends up [offX], [offY] pixels
     * from the middle of the room. The picture is [width] and [height] large without any zoom.
     */
    fun pinch(factor: Float, toX: Float, toY: Float, offX: Float, offY: Float, width: Float, height: Float) {
        scale = (scale * factor).coerceIn(1f, MOST)
        // Nobody hits it exactly.
        if (scale < 1.03f && factor < 1f) scale = 1f
        x = (toX - offX / (width * scale)).coerceIn(0f, 1f)
        y = (toY - offY / (height * scale)).coerceIn(0f, 1f)
    }

    /** Keeps the mouse pointer in sight. [wide] and [high] is how much of the picture is seen. Returns whether it moved. */
    fun follow(pointerX: Float, pointerY: Float, wide: Float, high: Float): Boolean {
        val (oldX, oldY) = x to y
        x = near(x, pointerX, wide)
        y = near(y, pointerY, high)
        return x != oldX || y != oldY
    }

    private fun near(middle: Float, pointer: Float, seen: Float): Float {
        if (seen >= 1f) return 0.5f
        val reach = seen * 0.38f
        return middle.coerceIn(pointer - reach, pointer + reach).coerceIn(seen / 2, 1 - seen / 2)
    }

    fun reset() {
        scale = 1f
        x = 0.5f
        y = 0.5f
    }

    private companion object {
        const val MOST = 6f
    }
}
