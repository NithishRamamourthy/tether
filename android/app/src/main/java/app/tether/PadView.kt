package app.tether

import android.content.Context
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.PathParser
import kotlin.math.hypot
import kotlin.math.min

/** One thing on the pad to press or push. Positions are in units of the pad's layout. */
private class Control(
    val name: String,
    val kind: Kind,
    val bit: Int,
    val x: Float,
    val y: Float,
    val width: Float,
    val height: Float = width,
) {
    enum class Kind { FACE, SHOULDER, TRIGGER, SMALL, CROSS, STICK }

    /** Where it is on the screen, with the user's changes. */
    val box = RectF()

    /** How far a stick is pushed, from -1 to 1. */
    var pushX = 0f
    var pushY = 0f
    var pressed = 0
}

/**
 * The gamepad on the screen. Around the picture its buttons are solid, and over it one can see through them.
 * Touches that hit no control go to [elsewhere].
 */
class PadView(context: Context, private val elsewhere: (MotionEvent, Int) -> Unit) : View(context) {
    var over = false
        set(value) {
            if (field != value) {
                field = value
                arrange()
            }
        }

    /** Without its controls, only touches for the mouse are left. */
    var shown = true
        set(value) {
            if (field != value) {
                field = value
                arrange()
                if (!value) Core.padGone(0)
            }
        }

    var sticks = true
        set(value) {
            if (field != value) {
                field = value
                arrange()
            }
        }

    /** While true, dragging moves the controls, and nothing is sent. */
    var editing = false

    /** Room that the screen's rounded corners and camera take away at each side. */
    var inset = 0f
        set(value) {
            if (field != value) {
                field = value
                arrange()
            }
        }
    var size = 1f
        set(value) {
            if (field != value) {
                field = value
                arrange()
            }
        }
    var solid = 0.65f
        set(value) {
            field = value
            invalidate()
        }

    private val state = PadState()
    private var controls = listOf<Control>()
    private val held = HashMap<Int, Control>()
    private val began = HashMap<Int, Triple<Float, Float, Long>>()
    private var unit = 1f
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val font = resources.getFont(R.font.figtree)
    private val shape = Path()
    private val crossShape = PathParser.createPathFromPathData(CROSS)
    private val arrows = PathParser.createPathFromPathData(ARROWS)
    private val icons = mapOf(
        "view" to PathParser.createPathFromPathData(Icons.VIEW),
        "menu" to PathParser.createPathFromPathData(Icons.MENU),
    )
    private val layoutName get() = if (over) "over" else "around"

    fun arrange() {
        letGo()
        if (width == 0 || height == 0) return
        unit = unit(width - 2 * inset, height.toFloat())
        val w = (width - 2 * inset) / unit
        val h = height / unit
        controls = when {
            !shown -> emptyList()
            over -> over(w, h)
            else -> around(w, h)
        }.filter { sticks || it.kind != Control.Kind.STICK }
        val choices = Model.choices
        for (control in controls) {
            val (dx, dy) = choices.moved(layoutName, control.name)
            place(control, control.x + dx, control.y + dy)
        }
        // A thumb on a control must not go back by accident. Everywhere else, the edges are Android's.
        systemGestureExclusionRects = controls.map { Rect().also(it.box::roundOut) }
        invalidate()
    }

    private fun place(control: Control, x: Float, y: Float) {
        val halfWidth = control.width * size * unit / 2
        val halfHeight = control.height * size * unit / 2
        val centerX = (inset + x * unit).coerceIn(halfWidth, maxOf(halfWidth, width - halfWidth))
        val centerY = (y * unit).coerceIn(halfHeight, maxOf(halfHeight, height - halfHeight))
        control.box.set(
            centerX - halfWidth,
            centerY - halfHeight,
            centerX + halfWidth,
            centerY + halfHeight,
        )
    }

    private fun around(w: Float, h: Float): List<Control> {
        val left = SIDE / 2
        val right = w - SIDE / 2
        return listOf(
            Control("LT", Control.Kind.TRIGGER, 0, 5.4f, 3.7f, 7.6f, 4.3f),
            Control("LB", Control.Kind.SHOULDER, PadState.LB, 13.2f, 3.7f, 6.8f, 4.3f),
            Control("RB", Control.Kind.SHOULDER, PadState.RB, w - 13.2f, 3.7f, 6.8f, 4.3f),
            Control("RT", Control.Kind.TRIGGER, 1, w - 5.4f, 3.7f, 7.6f, 4.3f),
            Control("L", Control.Kind.STICK, PadState.L3, left, h * 0.35f, 13.4f),
            Control("+", Control.Kind.CROSS, 0, left, h * 0.71f, 13f),
            Control("R", Control.Kind.STICK, PadState.R3, right, h * 0.71f, 12.8f),
        ) + faces(right, h * 0.35f, 5.1f, 6.4f)
    }

    private fun over(w: Float, h: Float) = listOf(
        Control("LT", Control.Kind.TRIGGER, 0, 9.4f, 5.2f, 13f, 5.4f),
        Control("LB", Control.Kind.SHOULDER, PadState.LB, 21.8f, 5.2f, 9.8f, 5.4f),
        Control("RB", Control.Kind.SHOULDER, PadState.RB, w - 21.8f, 5.2f, 9.8f, 5.4f),
        Control("RT", Control.Kind.TRIGGER, 1, w - 9.4f, 5.2f, 13f, 5.4f),
        Control("L", Control.Kind.STICK, PadState.L3, 13f, h * 0.42f, 15.5f),
        Control("+", Control.Kind.CROSS, 0, 25f, h * 0.76f, 13.5f),
        Control("R", Control.Kind.STICK, PadState.R3, w - 29f, h * 0.75f, 13f),
        Control("view", Control.Kind.SMALL, PadState.BACK, w / 2 - 6f, 5f, 5.4f, 4.4f),
        Control("menu", Control.Kind.SMALL, PadState.START, w / 2 + 6f, 5f, 5.4f, 4.4f),
    ) + faces(w - 14f, h * 0.40f, 6.2f, 7.4f)

    private fun faces(x: Float, y: Float, gap: Float, size: Float) = listOf(
        Control("Y", Control.Kind.FACE, PadState.Y, x, y - gap, size),
        Control("B", Control.Kind.FACE, PadState.B, x + gap, y, size),
        Control("A", Control.Kind.FACE, PadState.A, x, y + gap, size),
        Control("X", Control.Kind.FACE, PadState.X, x - gap, y, size),
    )

    override fun onSizeChanged(w: Int, h: Int, oldW: Int, oldH: Int) = arrange()

    // Touch.

    private fun find(x: Float, y: Float): Control? {
        // Fingers miss by a little.
        val near = unit * 0.9f
        return controls
            .filter {
                x > it.box.left - near && x < it.box.right + near &&
                    y > it.box.top - near && y < it.box.bottom + near
            }
            .minByOrNull { hypot(x - it.box.centerX(), y - it.box.centerY()) }
    }

    @Suppress("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        val index = event.actionIndex
        val id = event.getPointerId(index)
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                // Every movement at once, and not only before each picture.
                if (event.actionMasked == MotionEvent.ACTION_DOWN) requestUnbufferedDispatch(event)
                val control = find(event.getX(index), event.getY(index))
                if (control == null) {
                    if (!editing) elsewhere(event, index)
                } else if (control !in held.values || control.kind != Control.Kind.STICK) {
                    held[id] = control
                    began[id] = Triple(event.getX(index), event.getY(index), event.eventTime)
                    touch(control, id, event.getX(index), event.getY(index), true)
                }
            }
            MotionEvent.ACTION_MOVE -> for (i in 0 until event.pointerCount) {
                val pointer = event.getPointerId(i)
                val control = held[pointer]
                if (control == null) {
                    if (!editing) elsewhere(event, i)
                } else {
                    touch(control, pointer, event.getX(i), event.getY(i), false)
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val control = held.remove(id)
                val start = began.remove(id)
                if (control == null) {
                    if (!editing) elsewhere(event, index)
                } else {
                    release(control, start, event.eventTime)
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                if (!editing) elsewhere(event, index)
                letGo()
            }
        }
        invalidate()
        return true
    }

    private fun touch(control: Control, pointer: Int, x: Float, y: Float, first: Boolean) {
        val box = control.box
        if (editing) {
            val (startX, startY, _) = began.getValue(pointer)
            box.offset(x - startX, y - startY)
            began[pointer] = Triple(x, y, 0)
            return
        }
        when (control.kind) {
            Control.Kind.STICK -> {
                // Wherever the thumb lands is the middle, up to a point.
                val (startX, startY, _) = began.getValue(pointer)
                val reach = box.width() * 0.36f
                val offX = (startX - box.centerX()).coerceIn(-reach / 2, reach / 2)
                val offY = (startY - box.centerY()).coerceIn(-reach / 2, reach / 2)
                var pushX = (x - box.centerX() - offX) / reach
                var pushY = (y - box.centerY() - offY) / reach
                val length = hypot(pushX, pushY)
                if (length > 1) {
                    pushX /= length
                    pushY /= length
                }
                control.pushX = pushX
                control.pushY = pushY
                state.stick(control.name == "R", pushX, pushY)
            }
            Control.Kind.CROSS -> {
                val bits = PadState.cross(
                    (x - box.centerX()) / box.width() * 2,
                    (y - box.centerY()) / box.height() * 2,
                )
                if (bits != 0 && bits != control.pressed) feel()
                control.pressed = bits
                state.buttons = state.buttons and PadState.CROSS.inv() or bits
            }
            Control.Kind.TRIGGER -> if (first) {
                control.pressed = 1
                if (control.bit == 0) state.leftTrigger = 255 else state.rightTrigger = 255
                feel()
            }
            Control.Kind.FACE -> {
                // A thumb rolls from one button to the next.
                val now = find(x, y)?.takeIf { it.kind == Control.Kind.FACE } ?: control
                if (now !== control || first) {
                    if (now !== control) lift(control, pointer)
                    held[pointer] = now
                    now.pressed = 1
                    state.press(now.bit, true)
                    feel()
                }
            }
            else -> if (first) {
                control.pressed = 1
                state.press(control.bit, true)
                feel()
            }
        }
        state.send(0)
    }

    /** Another finger may still be on it. */
    private fun lift(control: Control, pointer: Int) {
        if (held.any { it.key != pointer && it.value === control }) return
        control.pressed = 0
        state.press(control.bit, false)
    }

    private fun release(control: Control, start: Triple<Float, Float, Long>?, time: Long) {
        if (editing) {
            val x = (control.box.centerX() - inset) / unit - control.x
            val y = control.box.centerY() / unit - control.y
            Model.choices.move(layoutName, control.name, x, y)
            place(control, control.x + x, control.y + y)
            return
        }
        when (control.kind) {
            Control.Kind.STICK -> {
                val tap = start != null && time - start.third < TAP &&
                    hypot(control.pushX, control.pushY) < 0.25f
                control.pushX = 0f
                control.pushY = 0f
                state.stick(control.name == "R", 0f, 0f)
                if (tap) {
                    // Long enough for a game that looks 30 times a second.
                    state.press(control.bit, true)
                    feel()
                    postDelayed({
                        state.press(control.bit, false)
                        state.send(0)
                    }, CLICK)
                }
            }
            Control.Kind.CROSS -> {
                control.pressed = 0
                state.buttons = state.buttons and PadState.CROSS.inv()
            }
            Control.Kind.TRIGGER -> if (held.none { it.value === control }) {
                control.pressed = 0
                if (control.bit == 0) state.leftTrigger = 0 else state.rightTrigger = 0
            }
            else -> lift(control, -1)
        }
        state.send(0)
    }

    /** Presses and lets go of a button that is not on the pad itself. */
    fun click(bit: Int) {
        state.press(bit, true)
        state.send(0)
        feel()
        postDelayed({
            state.press(bit, false)
            state.send(0)
        }, CLICK)
    }

    fun letGo() {
        held.clear()
        began.clear()
        for (control in controls) {
            control.pressed = 0
            control.pushX = 0f
            control.pushY = 0f
        }
        state.buttons = 0
        state.leftTrigger = 0
        state.rightTrigger = 0
        state.stick(false, 0f, 0f)
        state.stick(true, 0f, 0f)
        if (!editing && shown && isAttachedToWindow) state.send(0)
    }

    /** Tells the PC that there is a gamepad, before anything is pressed. */
    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        if (!editing && shown) state.send(0)
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        if (!editing && shown) Core.padGone(0)
    }

    private fun feel() {
        if (Model.choices.vibrate) performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
    }

    // Drawing.

    override fun onDraw(canvas: Canvas) {
        for (control in controls) {
            when (control.kind) {
                Control.Kind.STICK -> stick(canvas, control)
                Control.Kind.CROSS -> cross(canvas, control)
                else -> button(canvas, control)
            }
        }
    }

    private fun button(canvas: Canvas, control: Control) {
        val box = control.box
        val pressed = control.pressed != 0
        val round = min(box.width(), box.height()) / 2
        shape.reset()
        shape.addRoundRect(box, round, round, Path.Direction.CW)
        fill(canvas, shape, ground(pressed))
        if (over) edge(canvas, shape, unit * 0.14f)
        val color = (if (pressed) Look.onAccent else Look.text).toArgb()
        val icon = icons[control.name]
        if (icon != null) {
            val s = min(box.width(), box.height()) * 0.55f / 24
            stroke(color, 1.7f)
            canvas.save()
            canvas.translate(box.centerX() - 12 * s, box.centerY() - 12 * s)
            canvas.scale(s, s)
            canvas.drawPath(icon, paint)
            canvas.restore()
            paint.style = Paint.Style.FILL
            return
        }
        paint.color = color
        paint.typeface = Typeface.create(font, 600, false)
        paint.textAlign = Paint.Align.CENTER
        paint.textSize = box.height() * 0.36f
        canvas.drawText(
            control.name,
            box.centerX(),
            box.centerY() - (paint.ascent() + paint.descent()) / 2,
            paint,
        )
    }

    /** Over the game one can see through the buttons, as far as the user wants. */
    private fun ground(pressed: Boolean): Int {
        val color = (if (pressed) Look.accent else Look.ground).toArgb()
        val alpha = (solid * 255).toInt()
        return if (!over) color else withAlpha(color, if (pressed) maxOf(alpha, 150) else alpha)
    }

    /** Glass needs a rim, or it would be lost on a picture of the same colour. */
    private fun edge(canvas: Canvas, path: Path, width: Float) {
        stroke(withAlpha(Look.text.toArgb(), 110), width)
        canvas.drawPath(path, paint)
        paint.style = Paint.Style.FILL
    }

    private fun cross(canvas: Canvas, control: Control) {
        val scale = control.box.width() / 100
        canvas.save()
        canvas.translate(control.box.left, control.box.top)
        canvas.scale(scale, scale)
        fill(canvas, crossShape, ground(false))
        if (over) edge(canvas, crossShape, 1.4f)
        for ((bit, x, y) in ARMS) {
            if (control.pressed and bit == 0) continue
            paint.color = Look.accent.toArgb()
            canvas.drawCircle(x, y, 14f, paint)
        }
        fill(canvas, arrows, Look.text.toArgb())
        canvas.restore()
    }

    private fun stick(canvas: Canvas, control: Control) {
        val box = control.box
        val radius = box.width() / 2
        paint.color = Look.bezel.toArgb().let { if (over) withAlpha(it, (solid * 200).toInt()) else it }
        canvas.drawCircle(box.centerX(), box.centerY(), radius, paint)
        if (over) {
            stroke(withAlpha(Color.WHITE, 90), unit * 0.14f)
            canvas.drawCircle(box.centerX(), box.centerY(), radius, paint)
            paint.style = Paint.Style.FILL
        }
        val color = Look.accent.toArgb()
        paint.color = if (over) withAlpha(color, maxOf(150, (solid * 255).toInt())) else color
        canvas.drawCircle(box.centerX() + control.pushX * radius * 0.42f, box.centerY() + control.pushY * radius * 0.42f, radius * 0.61f, paint)
    }

    private fun fill(canvas: Canvas, path: Path, color: Int) {
        paint.style = Paint.Style.FILL
        paint.color = color
        canvas.drawPath(path, paint)
    }

    private fun stroke(color: Int, width: Float) {
        paint.style = Paint.Style.STROKE
        paint.strokeWidth = width
        paint.strokeCap = Paint.Cap.ROUND
        paint.strokeJoin = Paint.Join.ROUND
        paint.color = color
    }

    companion object {
        /** The width of the space at each side of the picture, in units. */
        const val SIDE = 19f

        /** The height of the row below the picture, in units. */
        const val ROW = 7.4f

        /** A wide phone is 52 units high. */
        fun unit(width: Float, height: Float) = min(height / 52f, width / 92f)

        private fun withAlpha(color: Int, alpha: Int) =
            color and 0xffffff or (alpha.coerceIn(0, 255) shl 24)

        private const val TAP = 200L
        private const val CLICK = 60L
        private val ARMS = listOf(
            Triple(PadState.UP, 50f, 18f),
            Triple(PadState.DOWN, 50f, 82f),
            Triple(PadState.LEFT, 18f, 50f),
            Triple(PadState.RIGHT, 82f, 50f),
        )
        private const val CROSS =
            "M41 4h18a7 7 0 0 1 7 7v16a7 7 0 0 0 7 7h16a7 7 0 0 1 7 7v18a7 7 0 0 1-7 7H73" +
                "a7 7 0 0 0-7 7v16a7 7 0 0 1-7 7H41a7 7 0 0 1-7-7V73a7 7 0 0 0-7-7H11" +
                "a7 7 0 0 1-7-7V41a7 7 0 0 1 7-7h16a7 7 0 0 0 7-7V11a7 7 0 0 1 7-7Z"
        private const val ARROWS =
            "M50 12l8 11H42ZM50 88l8-11H42ZM12 50l11-8v16ZM88 50l-11-8v16Z"
    }
}
