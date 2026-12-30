package app.tether

import android.accessibilityservice.AccessibilityService
import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.os.PowerManager
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.WindowManager.LayoutParams

/** The points of the arrow, of which 24 are its height. */
private val ARROW = listOf(0f to 0f, 0f to 19f, 4.6f to 15f, 7.7f to 22f, 10.6f to 20.7f, 7.6f to 14f, 13.6f to 13.6f)

private class Arrow(context: Context) : View(context) {
    private val unit = resources.displayMetrics.density
    private val path = Path().apply {
        ARROW.forEachIndexed { i, (x, y) -> if (i == 0) moveTo(x * unit, y * unit) else lineTo(x * unit, y * unit) }
        close()
    }
    private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE }
    private val edge = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = Color.BLACK
        style = Paint.Style.STROKE
        strokeWidth = 1.4f * unit
        strokeJoin = Paint.Join.ROUND
    }
    private var at = 0f to 0f

    fun go(x: Int, y: Int) {
        at = x.toFloat() to y.toFloat()
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        canvas.translate(at.first, at.second)
        canvas.drawPath(path, fill)
        canvas.drawPath(path, edge)
    }
}

/**
 * The pointer of another device, above everything else, also above the lock screen. Nothing can be touched on
 * it: a finger and the clicks go through to what is below.
 */
class GuestPointer(private val service: AccessibilityService) {
    private val windows = service.getSystemService(WindowManager::class.java)
    private var arrow: Arrow? = null

    private fun layout() = screenOf(service).let { screen ->
        LayoutParams(
            screen.widthPixels,
            screen.heightPixels,
            LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_TOUCHABLE or LayoutParams.FLAG_NOT_FOCUSABLE or LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                LayoutParams.FLAG_LAYOUT_NO_LIMITS or LayoutParams.FLAG_KEEP_SCREEN_ON,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.LEFT
            layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
    }

    fun show(x: Int, y: Int) {
        val shown = arrow ?: Arrow(service).also {
            arrow = it
            windows.addView(it, layout())
            wake()
        }
        shown.go(x, y)
    }

    /** Whoever brings the mouse wants to see something. The lock screen stays all the same. */
    @Suppress("DEPRECATION")
    private fun wake() {
        val power = service.getSystemService(PowerManager::class.java)
        if (power.isInteractive) return
        val flags = PowerManager.SCREEN_BRIGHT_WAKE_LOCK or PowerManager.ACQUIRE_CAUSES_WAKEUP
        power.newWakeLock(flags, "tether:pointer").acquire(3_000)
    }

    fun turned() {
        arrow?.let { windows.updateViewLayout(it, layout()) }
    }

    fun hide() {
        arrow?.let(windows::removeView)
        arrow = null
    }
}
