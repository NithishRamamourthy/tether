package app.tether

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.media.MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency
import android.media.MediaCodecInfo.CodecProfileLevel
import android.media.MediaCodecList
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Choreographer
import android.view.Display
import android.view.InputDevice
import android.view.MotionEvent
import android.view.PixelCopy
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import androidx.compose.ui.graphics.toArgb
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.min
import kotlin.math.roundToInt

/** Moves the PC's mouse pointer. */
object Pointer {
    private var last = 0L

    fun move(dx: Int, dy: Int) {
        val now = SystemClock.uptimeMillis()
        // It may be on the PC's own screen, where nobody here would find it.
        if (Model.second && Core.cursor() == 0L && now - last > 1000) Core.moveTo(32768, 32768)
        last = now
        Core.moveBy(dx, dy)
    }
}

/** Where the picture and the controls are. */
data class Arrangement(
    val pad: Boolean,
    val over: Boolean,
    /** Pixels that the keyboard and the row of keys above it cover. */
    val covered: Int,
    val cutLeft: Int,
    /** What lies above the picture while the phone is upright. */
    val head: Int,
    val cutRight: Int,
)

/** The PC's screen, its mouse pointer, and everything that is touched while playing. */
@SuppressLint("ViewConstructor")
class PlayView(context: Context, private val pc: Pc, private val fps: Int) :
    FrameLayout(context), SurfaceHolder.Callback, Choreographer.FrameCallback {
    private val density = resources.displayMetrics.density
    private val surface = SurfaceView(context)
    private val pointer = PointerView(context)
    val pad = PadView(context, ::elsewhere)
    val typing = TypingView(context)
    private val picture = RectF()

    /** The room for the picture, and its size there without any zoom. */
    private val room = RectF()
    private var plain = 0f to 0f
    private val zoom = Zoom()

    /** Fingers beside the controls, and how far apart two of them were at first. */
    private val touches = LinkedHashMap<Int, Pair<Float, Float>>()
    private var apart = 0f
    private var pinching = false
    private val frame = Path()
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private var running = false

    private val out = object : Direct.Out {
        override fun move(dx: Int, dy: Int) = Pointer.move(dx, dy)

        override fun button(button: Int, down: Boolean) {
            Core.button(button, down)
            // A click puts the PC's text cursor somewhere else.
            if (down) typing.startAnew()
        }

        override fun wheel(horizontal: Boolean, delta: Int) = Core.wheel(horizontal, delta)

        override fun point(x: Float, y: Float) = Core.moveTo(across(x), along(y))
    }

    private fun across(x: Float) = ((x - picture.left) / picture.width() * 65535).toInt().coerceIn(0, 65535)

    private fun along(y: Float) = ((y - picture.top) / picture.height() * 65535).toInt().coerceIn(0, 65535)

    /**
     * There is nothing to touch there, and it would land on the edge of the PC's screen, such as on
     * its taskbar. A finger may miss the picture by a little.
     */
    private fun isBeside(x: Float, y: Float) = (MISS * density).let {
        x < picture.left - it || x > picture.right + it || y < picture.top - it || y > picture.bottom + it
    }

    /** The pen has come down beside the picture, or is above such a place. */
    private var penBeside = false

    /** Android's number for each finger that the PC knows. */
    private val fingers = arrayOfNulls<Int>(10)
    private val trackpad = Trackpad(out, density)
    private val direct = Direct(out, density)

    /** The touchpad of a controller. */
    private val small = Trackpad(out, 2.5f)

    /** Called before each frame. */
    var onFrame: () -> Unit = {}

    /** The button under a controller's touchpad, while playing. */
    var onClick: (InputDevice?, Boolean) -> Unit = { _, _ -> }

    var arrangement = Arrangement(false, false, 0, 0, 0, 0)
        set(value) {
            if (field != value) {
                field = value
                requestLayout()
                invalidate()
            }
        }

    /** The width and height of the PC's screen. */
    var shape = 1920 to 1080
        set(value) {
            if (field != value) {
                field = value
                // Another screen, or it was turned.
                zoom.reset()
                Model.zoomed = false
                requestLayout()
                invalidate()
            }
        }

    init {
        setWillNotDraw(false)
        surface.holder.addCallback(this)
        addView(surface)
        addView(typing, LayoutParams(1, 1))
        addView(pointer)
        addView(pad)
        setOnCapturedPointerListener { _, event -> mouse(event) }
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        val now = arrangement
        val (w, h) = (right - left).toFloat() to (bottom - top).toFloat()
        val inset = maxOf(now.cutLeft, now.cutRight).toFloat()
        val unit = PadView.unit(w - 2 * inset, h)
        val area = RectF(0f, 0f, w, h - now.covered)
        val framed = now.pad && !now.over && now.covered == 0
        when {
            framed -> area.set(
                inset + PadView.SIDE * unit + unit,
                2.4f * unit,
                w - inset - PadView.SIDE * unit - unit,
                h - (PadView.ROW + 2.2f) * unit,
            )
            // Upright, the picture is at the top and the rest is the trackpad.
            h > w -> {
                area.top = now.head.toFloat()
                area.bottom = min(area.bottom, area.top + w * shape.second / shape.first)
            }
        }
        val scale = min(area.width() / shape.first, area.height() / shape.second)
        val (halfWidth, halfHeight) = shape.first * scale / 2 to shape.second * scale / 2
        picture.set(
            area.centerX() - halfWidth,
            area.centerY() - halfHeight,
            area.centerX() + halfWidth,
            area.centerY() + halfHeight,
        )
        if (now.covered > 0 && w > h) {
            // Beside the keyboard is no room for all of it, so show the part around the pointer.
            val by = min(w / shape.first, h / shape.second)
            val (wide, high) = shape.first * by to shape.second * by
            val visible = h - now.covered
            val y = (visible / 2 - pointer.height() * high).coerceIn(visible - high, 0f)
            picture.set((w - wide) / 2, y, (w + wide) / 2, y + high)
        }
        plain = if (framed || now.covered > 0) 0f to 0f else picture.width() to picture.height()
        room.set(0f, if (h > w) now.head.toFloat() else 0f, w, h)
        if (zoom.on && plain.first > 0) {
            val (wide, high) = plain
            val x = zoom.left(room.left, room.right, wide)
            // Upright, it grows down from its place at the top.
            val y = if (high * zoom.scale <= room.height() && h > w) room.top else zoom.top(room.top, room.bottom, high)
            picture.set(x, y, x + wide * zoom.scale, y + high * zoom.scale)
        }
        val at = android.graphics.Rect().also(picture::round)
        for (child in listOf(surface, pointer)) {
            child.measure(exactly(at.width()), exactly(at.height()))
            child.layout(at.left, at.top, at.right, at.bottom)
        }
        pad.measure(exactly(w.toInt()), exactly(h.toInt()))
        pad.layout(0, 0, w.toInt(), h.toInt())
        typing.layout(0, 0, 1, 1)
        frame.reset()
        if (framed) {
            val edge = 0.9f * unit
            val outer = RectF(at).apply { inset(-edge, -edge) }
            frame.addRoundRect(outer, 2f * unit, 2f * unit, Path.Direction.CW)
            frame.addRoundRect(RectF(at), 1.2f * unit, 1.2f * unit, Path.Direction.CCW)
        }
    }

    private fun exactly(size: Int) = MeasureSpec.makeMeasureSpec(size, MeasureSpec.EXACTLY)

    override fun onDraw(canvas: Canvas) {
        // Everything beside a large picture is dark, so that nothing distracts. Otherwise the landscape is seen.
        if (frame.isEmpty && width > height) canvas.drawColor(0xff0b060c.toInt())
    }

    override fun drawChild(canvas: Canvas, child: View, time: Long): Boolean {
        if (child === pointer && !frame.isEmpty) {
            paint.style = Paint.Style.FILL
            paint.color = Look.bezel.toArgb()
            canvas.drawPath(frame, paint)
        }
        return super.drawChild(canvas, child, time)
    }

    // The picture.

    override fun surfaceCreated(holder: SurfaceHolder) {
        val choices = Model.choices
        val wanted = if (choices.fps == 0) fps else min(choices.fps, fps)
        val (av1, decoder) = decoder() ?: run {
            Model.problem = "This device cannot decode the PC's video."
            Model.screen = Screen.Home
            return
        }
        if (Build.VERSION.SDK_INT >= 30) {
            holder.surface.setFrameRate(wanted.toFloat(), Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
        }
        val second = Model.second
        val (width, height) = if (second || Model.tv && choices.match) sizeFor(av1, decoder) else 0 to 0
        running = Core.play(
            pc.id, holder.surface, av1, decoder, wanted, choices.mbps, choices.sound, width, height, second,
            choices.hdr && !av1 && showsHdr(decoder), Clip.folder(context),
        )
        // Back from another app, the user wants to see what they saw before.
        if (Model.displays.first > 0) Core.show(Model.displays.first)
        if (Model.oneWindow) Core.oneWindow(true)
        // One from the surface before may still be waiting.
        Choreographer.getInstance().removeFrameCallback(this)
        Choreographer.getInstance().postFrameCallback(this)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) = Unit

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        running = false
        Clip.on = false
        inputAtOnce(false)
        Core.stop()
        Model.status = "Connecting"
    }

    override fun doFrame(time: Long) {
        if (!running) return
        inputAtOnce(true)
        // Later than that, a picture has to wait for the next one of the display.
        val deadline = time - display.appVsyncOffsetNanos - display.presentationDeadlineNanos
        Core.refreshed(System.nanoTime(), deadline, (1e9 / display.refreshRate).toLong())
        onFrame()
        if (zoom.on && !pinching && !Model.direct) {
            pointer.at()?.let { (x, y) ->
                if (zoom.follow(x, y, room.width() / picture.width(), room.height() / picture.height())) requestLayout()
            }
        }
        pointer.look(picture.width() / shape.first)
        Choreographer.getInstance().postFrameCallback(this)
    }

    /**
     * Android otherwise keeps movements of mice, controllers and their touchpads until the next
     * picture. Fingers are the business of [PadView]. Asked before each picture, because Android
     * forgets it when another view gets the focus. Costs nothing if it is so already.
     */
    private fun inputAtOnce(on: Boolean) {
        if (Build.VERSION.SDK_INT < 30) return
        val all = InputDevice.SOURCE_CLASS_JOYSTICK or InputDevice.SOURCE_CLASS_TRACKBALL or
            InputDevice.SOURCE_CLASS_POSITION
        rootView.requestUnbufferedDispatch(if (on) all else InputDevice.SOURCE_CLASS_NONE)
    }

    /** Keeps what is on the screen, and then goes on with [then]. */
    fun leave(then: () -> Unit) {
        val wanted = Model.choices.keepPicture && Model.status == null
        if (!wanted || !surface.holder.surface.isValid) return then()
        val height = 960 * shape.second / shape.first
        val copy = Bitmap.createBitmap(960, height, Bitmap.Config.ARGB_8888)
        PixelCopy.request(surface, copy, { result ->
            if (result == PixelCopy.SUCCESS) Model.savePicture(pc.id, copy)
            then()
        }, Handler(Looper.getMainLooper()))
    }

    /** The size of this display, or a smaller one if the decoder cannot keep up. */
    private fun sizeFor(av1: Boolean, decoder: String): Pair<Int, Int> {
        val mode = display.mode
        val size = maxOf(mode.physicalWidth, mode.physicalHeight) to minOf(mode.physicalWidth, mode.physicalHeight)
        val can = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.find { it.name == decoder }
            ?.getCapabilitiesForType(if (av1) "video/av01" else "video/hevc")?.videoCapabilities
        val fits = can?.areSizeAndRateSupported(size.first, size.second, 60.0) == true
        if (!fits) return 1920 to 1080
        // Windows would draw everything far too small for a phone with more.
        val by = if (Model.tv) 1f else min(1f, 1080f / size.second)
        return (size.first * by / 2).toInt() * 2 to (size.second * by / 2).toInt() * 2
    }

    /** Whether both the screen and the decoder can do HDR10. */
    @Suppress("DEPRECATION") // The new way needs Android 14.
    private fun showsHdr(decoder: String): Boolean {
        val screen = display.hdrCapabilities?.supportedHdrTypes ?: return false
        val ten = setOf(CodecProfileLevel.HEVCProfileMain10, CodecProfileLevel.HEVCProfileMain10HDR10)
        val can = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.find { it.name == decoder }
            ?.getCapabilitiesForType("video/hevc")?.profileLevels.orEmpty()
        return Display.HdrCapabilities.HDR_TYPE_HDR10 in screen && can.any { it.profile in ten }
    }

    /** Whether it is AV1, and the name of the best decoder. Both kinds of PC can send HEVC. */
    private fun decoder(): Pair<Boolean, String>? {
        val all = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.filter { !it.isEncoder }
        for ((av1, type) in listOf(false to "video/hevc", true to "video/av01")) {
            val best = all
                .filter { codec -> codec.supportedTypes.any { it.equals(type, true) } }
                .maxByOrNull {
                    val quick = Build.VERSION.SDK_INT >= 30 &&
                        it.getCapabilitiesForType(type).isFeatureSupported(FEATURE_LowLatency)
                    (if (it.isHardwareAccelerated) 2 else 0) + (if (quick) 1 else 0)
                }
            if (best != null) return av1 to best.name
        }
        return null
    }

    // Touch and mouse.

    private fun elsewhere(event: MotionEvent, index: Int) {
        val id = event.getPointerId(index)
        val (x, y) = event.getX(index) to event.getY(index)
        if (Model.touches) {
            if (isPen(event, index) && pen(event, index)) return
            if (Model.choices.fingers) return finger(event, id, x, y)
        }
        trackpad.speed = Model.choices.speed
        val direct = Model.direct
        if (pinch(event, id, x, y)) return
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN ->
                if (!direct) trackpad.down(id, x, y, event.eventTime)
                else if (!isBeside(x, y)) this.direct.down(id, x, y, event.eventTime)
            MotionEvent.ACTION_MOVE -> if (direct) this.direct.move(id, x, y) else trackpad.move(id, x, y)
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP ->
                if (direct) this.direct.up(id, event.eventTime) else trackpad.up(id, event.eventTime)
            MotionEvent.ACTION_CANCEL -> letGo()
        }
    }

    private fun finger(event: MotionEvent, id: Int, x: Float, y: Float) {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val free = fingers.indexOf(null)
                if (free < 0 || isBeside(x, y)) return
                fingers[free] = id
                Core.touch(free, 0, across(x), along(y))
                typing.startAnew()
            }
            MotionEvent.ACTION_MOVE -> {
                val finger = fingers.indexOf(id)
                if (finger >= 0) Core.touch(finger, 1, across(x), along(y))
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val finger = fingers.indexOf(id)
                if (finger < 0) return
                fingers[finger] = null
                // Android found out that it was the palm of the hand.
                val isPalm = Build.VERSION.SDK_INT >= 33 && event.flags and MotionEvent.FLAG_CANCELED != 0
                Core.touch(finger, if (isPalm) 3 else 2, across(x), along(y))
            }
            MotionEvent.ACTION_CANCEL -> liftFingers()
        }
    }

    private fun liftFingers() {
        for ((finger, id) in fingers.withIndex()) if (id != null) Core.touch(finger, 3, 0, 0)
        fingers.fill(null)
    }

    private fun isPen(event: MotionEvent, index: Int) =
        event.getToolType(index).let { it == MotionEvent.TOOL_TYPE_STYLUS || it == MotionEvent.TOOL_TYPE_ERASER }

    /** Returns whether it is for the picture. Beside that, a pen is as good as a finger. */
    private fun pen(event: MotionEvent, index: Int): Boolean {
        when (event.actionMasked) {
            // A stroke may go beyond the edge once it has begun.
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> Unit
            else -> penBeside = isBeside(event.getX(index), event.getY(index))
        }
        val near = when (event.actionMasked) {
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_HOVER_EXIT -> false
            else -> !penBeside
        }
        val down = when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN, MotionEvent.ACTION_MOVE -> !penBeside
            else -> false
        }
        if (event.actionMasked == MotionEvent.ACTION_DOWN) typing.startAnew()
        val bits = Stylus.bits(
            near,
            down,
            event.buttonState and MotionEvent.BUTTON_STYLUS_PRIMARY != 0,
            event.getToolType(index) == MotionEvent.TOOL_TYPE_ERASER,
        )
        fun send(x: Float, y: Float, pressure: Float, tilt: Float, orientation: Float) {
            val (right, back) = Stylus.tilts(tilt, orientation)
            Core.pen(bits, (pressure * 1024).toInt(), right, back, across(x), along(y))
        }
        // All points of a stroke count, also those since the last event.
        for (i in 0 until event.historySize) {
            send(
                event.getHistoricalX(index, i),
                event.getHistoricalY(index, i),
                event.getHistoricalPressure(index, i),
                event.getHistoricalAxisValue(MotionEvent.AXIS_TILT, index, i),
                event.getHistoricalOrientation(index, i),
            )
        }
        send(
            event.getX(index),
            event.getY(index),
            event.getPressure(index),
            event.getAxisValue(MotionEvent.AXIS_TILT, index),
            event.getOrientation(index),
        )
        return !penBeside
    }

    /** A pen that is near the screen shows its place there already. */
    override fun dispatchHoverEvent(event: MotionEvent): Boolean {
        if (!Model.touches || !isPen(event, 0)) return super.dispatchHoverEvent(event)
        pen(event, 0)
        return true
    }

    /** Two fingers that move apart or together. Returns whether the touch is no business of the PC. */
    private fun pinch(event: MotionEvent, id: Int, x: Float, y: Float): Boolean {
        val was = pinching
        fun distance() = touches.values.toList().let { (a, b) -> hypot(a.first - b.first, a.second - b.second) }
        fun middle() = touches.values.toList().let { (a, b) -> (a.first + b.first) / 2 to (a.second + b.second) / 2 }
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                if (event.actionMasked == MotionEvent.ACTION_DOWN) touches.clear()
                if (touches.isEmpty()) pinching = false
                touches[id] = x to y
                if (touches.size == 2) apart = distance()
                return pinching
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL -> {
                touches.remove(id)
                if (event.actionMasked == MotionEvent.ACTION_CANCEL) touches.clear()
                if (touches.isEmpty()) pinching = false
                // Those that began a pinch were taken from the PC already.
                return was && event.actionMasked != MotionEvent.ACTION_CANCEL
            }
            MotionEvent.ACTION_MOVE -> {
                if (id !in touches) return pinching
                if (touches.size != 2 || plain.first == 0f) {
                    touches[id] = x to y
                    return pinching
                }
                val (fromX, fromY) = middle()
                val before = distance()
                touches[id] = x to y
                val now = distance()
                if (!pinching) {
                    // Fingers that scroll never keep exactly the same distance.
                    if (abs(now - apart) < PINCH * density) return false
                    pinching = true
                    letGo()
                }
                if (before < 1 || picture.width() < 1) return true
                val (toX, toY) = middle()
                zoom.pinch(
                    now / before,
                    (fromX - picture.left) / picture.width(),
                    (fromY - picture.top) / picture.height(),
                    toX - room.centerX(),
                    toY - room.centerY(),
                    plain.first,
                    plain.second,
                )
                Model.zoomed = zoom.on
                requestLayout()
                return true
            }
        }
        return pinching
    }

    fun letGo() {
        small.cancel()
        trackpad.cancel()
        direct.cancel()
        liftFingers()
    }

    /** A mouse that is connected to this device. */
    private fun mouse(event: MotionEvent): Boolean {
        if (event.isFromSource(InputDevice.SOURCE_TOUCHPAD)) return touchpad(event)
        if (!event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> {
                var (dx, dy) = event.x to event.y
                for (i in 0 until event.historySize) {
                    dx += event.getHistoricalX(i)
                    dy += event.getHistoricalY(i)
                }
                Core.moveBy(dx.roundToInt(), dy.roundToInt())
            }
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                val button = when (event.actionButton) {
                    MotionEvent.BUTTON_PRIMARY -> Trackpad.LEFT
                    MotionEvent.BUTTON_SECONDARY -> Trackpad.RIGHT
                    MotionEvent.BUTTON_TERTIARY -> Trackpad.MIDDLE
                    else -> return true
                }
                out.button(button, event.actionMasked == MotionEvent.ACTION_BUTTON_PRESS)
            }
            MotionEvent.ACTION_SCROLL -> {
                val (x, y) = event.getAxisValue(MotionEvent.AXIS_HSCROLL) to event.getAxisValue(MotionEvent.AXIS_VSCROLL)
                if (y != 0f) Core.wheel(false, (y * 120).toInt())
                if (x != 0f) Core.wheel(true, (x * 120).toInt())
            }
        }
        return true
    }

    /** Takes the touchpad of a controller, or gives it back to Android. */
    fun capture(on: Boolean) {
        if (on) {
            takeFocus()
            requestPointerCapture()
        } else {
            releasePointerCapture()
            // Otherwise the ring of a menu could move onto the picture, and be lost there.
            isFocusable = false
            small.cancel()
        }
    }

    private fun takeFocus() {
        isFocusable = true
        isFocusableInTouchMode = true
        requestFocus()
    }

    private fun touchpad(event: MotionEvent): Boolean {
        // In games, a palm on it must not move the mouse.
        if (Model.route != Route.DESKTOP) {
            when (event.actionMasked) {
                MotionEvent.ACTION_BUTTON_PRESS -> onClick(event.device, true)
                MotionEvent.ACTION_BUTTON_RELEASE -> onClick(event.device, false)
            }
            return true
        }
        // One swipe across is about a third of the screen, more if it is quick.
        val width = event.device?.getMotionRange(MotionEvent.AXIS_X)?.range ?: 1920f
        fun x(index: Int) = event.getX(index) * PAD_WIDTH / width
        fun y(index: Int) = event.getY(index) * PAD_WIDTH / width
        small.speed = Model.choices.pointer
        val index = event.actionIndex
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN ->
                small.down(event.getPointerId(index), x(index), y(index), event.eventTime)
            MotionEvent.ACTION_MOVE ->
                for (i in 0 until event.pointerCount) small.move(event.getPointerId(i), x(i), y(i))
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> small.up(event.getPointerId(index), event.eventTime)
            MotionEvent.ACTION_CANCEL -> small.cancel()
            MotionEvent.ACTION_BUTTON_PRESS, MotionEvent.ACTION_BUTTON_RELEASE -> {
                small.noTap()
                // Two fingers on it make it the right button, as on laptops.
                if (event.actionMasked == MotionEvent.ACTION_BUTTON_PRESS) {
                    pressed = if (event.pointerCount > 1) Trackpad.RIGHT else Trackpad.LEFT
                    out.button(pressed, true)
                } else {
                    out.button(pressed, false)
                }
            }
        }
        return true
    }

    private var pressed = Trackpad.LEFT

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        val mouse = event.isFromSource(InputDevice.SOURCE_MOUSE) && !hasPointerCapture()
        if (mouse && event.actionMasked == MotionEvent.ACTION_DOWN) {
            takeFocus()
            requestPointerCapture()
        }
        return mouse
    }

    private companion object {
        /** How much closer or further apart two fingers are when they zoom and do not scroll. */
        const val PINCH = 28f

        /** How far a finger may miss the picture. */
        const val MISS = 16f

        /** In the units of [Trackpad], times its density. */
        const val PAD_WIDTH = 1200f
    }
}

/** The PC's mouse pointer. It travels apart from the picture, so that it is quicker. */
private class PointerView(context: Context) : View(context) {
    private class Shape(val picture: Bitmap, val hotX: Int, val hotY: Int)

    private val shapes = HashMap<Int, Shape>()
    private val paint = Paint(Paint.FILTER_BITMAP_FLAG)
    private var cursor = 0L
    private var scale = 1f
    private val place = RectF()

    fun look(scale: Float) {
        val now = Core.cursor()
        val id = (now ushr 32).toInt()
        if (now != 0L && id !in shapes) {
            Core.shape(id)?.let {
                // Shapes from an earlier session go, before they add up.
                if (shapes.size > 200) shapes.clear()
                val picture = Bitmap.createBitmap(it, 4, it[0], it[0], it[1], Bitmap.Config.ARGB_8888)
                shapes[id] = Shape(picture, it[2], it[3])
                cursor = 0
            }
        }
        if (now == cursor && scale == this.scale) return
        cursor = now
        this.scale = scale
        invalidate()
    }

    /** Where the pointer is, from 0 to 1. Null if it is not on this screen. */
    fun at() = if (cursor == 0L) null else (cursor ushr 16 and 0xffff) / 65535f to (cursor and 0xffff) / 65535f

    /** How far down the pointer is, from 0 to 1. */
    fun height() = (cursor and 0xffff) / 65535f

    override fun onDraw(canvas: Canvas) {
        if (cursor == 0L) return
        val shape = shapes[(cursor ushr 32).toInt()] ?: return
        // Small screens still need a pointer that one can see.
        val by = maxOf(scale, resources.displayMetrics.density * 0.45f)
        val x = (cursor ushr 16 and 0xffff) / 65535f * width - shape.hotX * by
        val y = (cursor and 0xffff) / 65535f * height - shape.hotY * by
        place.set(x, y, x + shape.picture.width * by, y + shape.picture.height * by)
        canvas.drawBitmap(shape.picture, null, place, paint)
    }
}
