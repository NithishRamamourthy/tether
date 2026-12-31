package app.tether

import android.content.Context
import android.hardware.input.InputManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.os.VibrationEffect
import android.os.Vibrator
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.math.hypot

/** Everything about one gamepad, as XInput has it. */
class PadState {
    var buttons = 0
    var leftTrigger = 0
    var rightTrigger = 0
    var leftX = 0
    var leftY = 0
    var rightX = 0
    var rightY = 0

    /** Every button that is down. A trigger counts from the middle of its way. */
    val held: Int
        get() = buttons or (if (leftTrigger > 100) LT else 0) or (if (rightTrigger > 100) RT else 0)

    fun press(bit: Int, down: Boolean) {
        buttons = if (down) buttons or bit else buttons and bit.inv()
    }

    /** From -1 to 1. Down is positive, as on Android. */
    fun stick(right: Boolean, x: Float, y: Float) {
        val (wideX, wideY) = axis(x) to axis(-y)
        if (right) {
            rightX = wideX
            rightY = wideY
        } else {
            leftX = wideX
            leftY = wideY
        }
    }

    fun send(index: Int, playstation: Boolean = false) =
        Core.pad(index, buttons, leftTrigger, rightTrigger, leftX, leftY, rightX, rightY, playstation).also {
            android.util.Log.i("TRY", "pad $index buttons ${buttons.toString(16)} triggers $leftTrigger $rightTrigger playstation $playstation")
        }

    companion object {
        const val UP = 0x1
        const val DOWN = 0x2
        const val LEFT = 0x4
        const val RIGHT = 0x8
        const val START = 0x10
        const val BACK = 0x20
        const val L3 = 0x40
        const val R3 = 0x80
        const val LB = 0x100
        const val RB = 0x200
        const val GUIDE = 0x400

        /** The button under the touchpad of a PlayStation controller, in a bit that XInput does not use. */
        const val TOUCHPAD = 0x800
        const val A = 0x1000
        const val B = 0x2000
        const val X = 0x4000
        const val Y = 0x8000

        /** Not of XInput, where triggers are no buttons. */
        const val LT = 0x10000
        const val RT = 0x20000
        val CONTROLS = intArrayOf(A, B, X, Y, LB, RB, LT, RT, L3, R3, BACK, START, UP, DOWN, LEFT, RIGHT)
        const val CROSS = UP or DOWN or LEFT or RIGHT

        fun axis(value: Float) = (value.coerceIn(-1f, 1f) * 32767).toInt()

        /** The directions of the D-pad. Between two of them, both count. */
        fun cross(x: Float, y: Float): Int {
            val length = hypot(x, y)
            if (length < 0.2f) return 0
            var bits = 0
            if (x / length > DIAGONAL) bits = bits or RIGHT
            if (x / length < -DIAGONAL) bits = bits or LEFT
            if (y / length > DIAGONAL) bits = bits or DOWN
            if (y / length < -DIAGONAL) bits = bits or UP
            return bits
        }

        private const val DIAGONAL = 0.38f

        fun bit(keyCode: Int) = when (keyCode) {
            KeyEvent.KEYCODE_BUTTON_A -> A
            KeyEvent.KEYCODE_BUTTON_B -> B
            KeyEvent.KEYCODE_BUTTON_X -> X
            KeyEvent.KEYCODE_BUTTON_Y -> Y
            KeyEvent.KEYCODE_BUTTON_L1 -> LB
            KeyEvent.KEYCODE_BUTTON_R1 -> RB
            KeyEvent.KEYCODE_BUTTON_THUMBL -> L3
            KeyEvent.KEYCODE_BUTTON_THUMBR -> R3
            KeyEvent.KEYCODE_BUTTON_START -> START
            KeyEvent.KEYCODE_BUTTON_SELECT -> BACK
            KeyEvent.KEYCODE_BUTTON_MODE -> GUIDE
            KeyEvent.KEYCODE_BUTTON_1 -> TOUCHPAD
            KeyEvent.KEYCODE_DPAD_UP -> UP
            KeyEvent.KEYCODE_DPAD_DOWN -> DOWN
            KeyEvent.KEYCODE_DPAD_LEFT -> LEFT
            KeyEvent.KEYCODE_DPAD_RIGHT -> RIGHT
            else -> 0
        }
    }
}

/** How one gamepad names its axes and buttons. Android versions and drivers differ in that. */
private class Naming(device: InputDevice) {
    private val ranges = device.motionRanges.filter { it.isFromSource(InputDevice.SOURCE_JOYSTICK) }
        .associateBy { it.axis }

    /**
     * Older phones know no PlayStation controllers, and just count their buttons. The third button
     * gives it away, since no known controller has a C.
     */
    private val counted = device.vendorId == SONY && device.hasKeys(KeyEvent.KEYCODE_BUTTON_C)[0]
    private val left = first(MotionEvent.AXIS_LTRIGGER, MotionEvent.AXIS_BRAKE)
    private val right = first(MotionEvent.AXIS_RTRIGGER, MotionEvent.AXIS_GAS)
    private val second = MotionEvent.AXIS_RX in ranges && MotionEvent.AXIS_RY in ranges

    /** Two axes are the right stick, and the other two the triggers. */
    private val swapped = left == null && second && !counted
    val stickX = if (swapped) MotionEvent.AXIS_RX else MotionEvent.AXIS_Z
    val stickY = if (swapped) MotionEvent.AXIS_RY else MotionEvent.AXIS_RZ
    val leftTrigger = left ?: MotionEvent.AXIS_Z.takeIf { swapped }
        ?: MotionEvent.AXIS_RX.takeIf { counted && second }
    val rightTrigger = right ?: MotionEvent.AXIS_RZ.takeIf { swapped }
        ?: MotionEvent.AXIS_RY.takeIf { counted && second }
    val hat = MotionEvent.AXIS_HAT_X in ranges

    /** The button under the touchpad is one of its keys. */
    val clicks = counted || device.hasKeys(KeyEvent.KEYCODE_BUTTON_1)[0]

    /** Axes that have moved. Before that, Android says zero, which can be half pressed. */
    private val awake = HashSet<Int>()

    private fun first(vararg axes: Int) = axes.firstOrNull { it in ranges }

    fun trigger(event: MotionEvent, axis: Int): Int {
        val value = event.getAxisValue(axis)
        if (value != 0f) awake += axis
        val lowest = ranges[axis]?.min ?: 0f
        if (axis !in awake) return 0
        return ((value - lowest) / (1 - lowest) * 255).toInt().coerceIn(0, 255)
    }

    fun key(code: Int) = if (counted) COUNTED[code] ?: code else code

    companion object {
        const val SONY = 0x054c

        /** In the order in which a PlayStation controller counts: square, cross, circle... */
        private val COUNTED = mapOf(
            KeyEvent.KEYCODE_BUTTON_A to KeyEvent.KEYCODE_BUTTON_X,
            KeyEvent.KEYCODE_BUTTON_B to KeyEvent.KEYCODE_BUTTON_A,
            KeyEvent.KEYCODE_BUTTON_C to KeyEvent.KEYCODE_BUTTON_B,
            KeyEvent.KEYCODE_BUTTON_X to KeyEvent.KEYCODE_BUTTON_Y,
            KeyEvent.KEYCODE_BUTTON_Y to KeyEvent.KEYCODE_BUTTON_L1,
            KeyEvent.KEYCODE_BUTTON_Z to KeyEvent.KEYCODE_BUTTON_R1,
            KeyEvent.KEYCODE_BUTTON_L1 to KeyEvent.KEYCODE_BUTTON_L2,
            KeyEvent.KEYCODE_BUTTON_R1 to KeyEvent.KEYCODE_BUTTON_R2,
            KeyEvent.KEYCODE_BUTTON_L2 to KeyEvent.KEYCODE_BUTTON_SELECT,
            KeyEvent.KEYCODE_BUTTON_R2 to KeyEvent.KEYCODE_BUTTON_START,
            KeyEvent.KEYCODE_BUTTON_SELECT to KeyEvent.KEYCODE_BUTTON_THUMBL,
            KeyEvent.KEYCODE_BUTTON_START to KeyEvent.KEYCODE_BUTTON_THUMBR,
            // The touchpad and the microphone, which an Xbox controller does not have.
            KeyEvent.KEYCODE_BUTTON_THUMBL to KeyEvent.KEYCODE_BUTTON_1,
            KeyEvent.KEYCODE_BUTTON_THUMBR to KeyEvent.KEYCODE_BUTTON_2,
        )
    }
}

/** The controller that was used last, for the names of its buttons. */
enum class Brand { NONE, SONY, OTHER }

/** The gamepads that are connected to this device, and a TV's remote control. */
class RealPads(context: Context, private val vibrator: Vibrator?) : InputManager.InputDeviceListener {
    private class Pad(val device: Int, val sony: Boolean, val clicks: Boolean) {
        val state = PadState()

        /** What was down when the buttons got another meaning, until it is let go of. */
        var ignored = 0
    }

    private val manager = context.getSystemService(InputManager::class.java)
    private val pads = arrayOfNulls<Pad>(4)
    private val namings = HashMap<Int, Naming>()
    private val main = Handler(Looper.getMainLooper())
    private var route = Route.MENU

    /** The slot that was used last. */
    private var last = 0
    private val holding = Runnable {
        Model.openPanel(true)
        changed()
    }

    private val out = object : Desktop.Out {
        override fun move(dx: Int, dy: Int) = Pointer.move(dx, dy)
        override fun button(button: Int, down: Boolean) = Core.button(button, down)
        override fun wheel(horizontal: Boolean, delta: Int) = Core.wheel(horizontal, delta)
        override fun key(key: Key, down: Boolean) = Core.key(key.scan, key.extended, down)
        override fun keyboard() {
            Board.open(Board.Pc)
            // Not at once, because whoever called is still busy with the button.
            main.post(::changed)
        }
    }
    private val desktops = Array(4) { Desktop(out) }

    /** The arrows of a remote move the pointer, faster the longer they are held. */
    private val remote = Desktop(out)
    private var arrows = 0
    private var arrowsSince = 0L
    private var lastTick = 0L

    var any by mutableStateOf(false)
        private set
    var brand by mutableStateOf(Brand.NONE)
        private set

    /** The names of all that are connected. */
    var names by mutableStateOf(listOf<String>())
        private set

    /** A controller, such as a DualSense, has a touchpad. */
    var touchpad by mutableStateOf(false)
        private set

    init {
        manager.registerInputDeviceListener(this, null)
        look()
    }

    fun close() {
        main.removeCallbacksAndMessages(null)
        manager.unregisterInputDeviceListener(this)
    }

    private fun naming(device: InputDevice) = namings.getOrPut(device.id) { Naming(device) }

    private fun look() {
        val devices = manager.inputDeviceIds.toList().mapNotNull(InputDevice::getDevice)
        val real = devices.filter(::isPad)
        any = real.isNotEmpty()
        names = real.map { it.name }
        touchpad = devices.any { it.supportsSource(InputDevice.SOURCE_TOUCHPAD) && !it.isVirtual }
        if (real.isEmpty()) brand = Brand.NONE else if (brand == Brand.NONE) brand = brandOf(real[0])
    }

    private fun brandOf(device: InputDevice) =
        if (device.vendorId == Naming.SONY) Brand.SONY else Brand.OTHER

    fun isPad(device: InputDevice?) = device != null && !device.isVirtual &&
        device.supportsSource(InputDevice.SOURCE_GAMEPAD) &&
        device.supportsSource(InputDevice.SOURCE_JOYSTICK)

    private fun slot(device: InputDevice): Int {
        if (brand != brandOf(device)) brand = brandOf(device)
        val known = pads.indexOfFirst { it?.device == device.id }
        val slot = if (known >= 0) known else pads.indexOfFirst { it == null }
        if (slot >= 0) {
            if (known < 0) pads[slot] = Pad(device.id, device.vendorId == Naming.SONY, naming(device).clicks)
            last = slot
        }
        return slot
    }

    /**
     * Takes a key of a gamepad. Returns the Xbox name of the button for a menu, 0 if it is used up,
     * and null if it was no gamepad's.
     */
    fun key(event: KeyEvent): Int? {
        val device = event.device
        if (!isPad(device)) return null
        changed()
        // Android makes arrow keys of sticks. The stick itself is known already.
        if (event.flags and KeyEvent.FLAG_FALLBACK != 0) return if (route == Route.MENU) event.keyCode else 0
        val slot = slot(device)
        val pad = pads.getOrNull(slot) ?: return 0
        val state = pad.state
        val down = event.action == KeyEvent.ACTION_DOWN
        val naming = naming(device)
        val code = naming.key(event.keyCode)
        val bit = PadState.bit(code)
        // What closed the keyboard must not go back a page as well when it is let go of.
        val old = pad.ignored and bit != 0
        when {
            bit != 0 -> state.press(bit, down)
            // Some pads have triggers that are only on or off.
            code == KeyEvent.KEYCODE_BUTTON_L2 && naming.leftTrigger == null ->
                state.leftTrigger = if (down) 255 else 0
            code == KeyEvent.KEYCODE_BUTTON_R2 && naming.rightTrigger == null ->
                state.rightTrigger = if (down) 255 else 0
            !KeyEvent.isGamepadButton(event.keyCode) -> return null
        }
        if (event.repeatCount == 0) {
            main.removeCallbacks(holding)
            val playing = route == Route.GAME || route == Route.DESKTOP
            if (playing && down && state.held == PadState.START) main.postDelayed(holding, HOLD_TIME)
            deliver(slot)
        }
        return if (route == Route.MENU && !old) code else 0
    }

    /** Whether the movement is used up. */
    fun motion(event: MotionEvent): Boolean {
        val device = event.device
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK) || !isPad(device)) return false
        changed()
        val slot = slot(device)
        val state = pads.getOrNull(slot)?.state ?: return false
        val naming = naming(device)
        state.stick(false, event.getAxisValue(MotionEvent.AXIS_X), event.getAxisValue(MotionEvent.AXIS_Y))
        state.stick(true, event.getAxisValue(naming.stickX), event.getAxisValue(naming.stickY))
        naming.leftTrigger?.let { state.leftTrigger = naming.trigger(event, it) }
        naming.rightTrigger?.let { state.rightTrigger = naming.trigger(event, it) }
        if (naming.hat) {
            val cross = PadState.cross(
                event.getAxisValue(MotionEvent.AXIS_HAT_X),
                event.getAxisValue(MotionEvent.AXIS_HAT_Y),
            )
            state.buttons = state.buttons and PadState.CROSS.inv() or cross
        }
        deliver(slot)
        return route != Route.MENU
    }

    private fun deliver(slot: Int) {
        val pad = pads[slot] ?: return
        val state = pad.state
        pad.ignored = pad.ignored and state.held
        val held = state.held and pad.ignored.inv()
        val choices = Model.choices
        when (route) {
            Route.MENU -> Unit
            Route.BOARD -> {
                Board.pad(held, state)
                changed()
            }
            Route.DESKTOP -> desktops[slot].run {
                speed = choices.pointer
                dead = choices.dead
                action = ::actionOf
                pad(state, held, SystemClock.uptimeMillis())
            }
            Route.GAME -> send(slot, forGame(state, pad.ignored, choices.dead) { choices.task(GAME, it, it) })
        }
    }

    private fun send(slot: Int, state: PadState) {
        val pad = pads[slot] ?: return
        val playstation = pad.sony && Model.choices.playstation
        // Games have their map there. Where Android keeps the touchpad to itself, Create has to do.
        val alone = !touchpad && !pad.clicks
        if (playstation && alone && state.buttons and PadState.BACK != 0) state.press(PadState.TOUCHPAD, true)
        state.send(slot, playstation)
    }

    /** The button under the touchpad, where Android has made that a [device] of its own. */
    fun click(device: InputDevice?, down: Boolean) {
        // Both parts of a controller have the same descriptor.
        val same = pads.indexOfFirst { it != null && InputDevice.getDevice(it.device)?.descriptor == device?.descriptor }
        val slot = if (same >= 0) same else pads.indexOfFirst { it?.sony == true }
        val pad = pads.getOrNull(slot) ?: return
        pad.state.press(PadState.TOUCHPAD, down)
        deliver(slot)
    }

    /** Presses the Xbox or PS button of the controller that was used last. False if there is none. */
    fun guide(): Boolean {
        val slot = if (pads[last] != null) last else pads.indexOfFirst { it != null }
        if (slot < 0) return false
        changed()
        fun press(down: Boolean) {
            pads[slot]?.state?.press(PadState.GUIDE, down)
            deliver(slot)
        }
        press(true)
        main.postDelayed({ press(false) }, GUIDE_TIME)
        return true
    }

    /** Call this after anything that may give the buttons another meaning. */
    fun changed() {
        val now = Model.route
        if (now == route) return
        val before = route
        route = now
        main.removeCallbacks(holding)
        when (before) {
            Route.GAME -> {
                pads.indices.forEach { send(it, PadState()) }
                remote.cancel()
            }
            Route.DESKTOP -> {
                desktops.forEach(Desktop::cancel)
                remote.cancel()
            }
            Route.BOARD -> Board.letGo()
            Route.MENU -> Unit
        }
        arrows = 0
        pads.forEach {
            it?.run {
                // The touchpad goes back to Android with the picture, so nobody hears it being let go of.
                state.press(PadState.TOUCHPAD, false)
                ignored = state.held
            }
        }
    }

    /** Before each frame while playing. */
    fun tick() {
        val now = SystemClock.uptimeMillis()
        val seconds = (now - lastTick).coerceIn(0, 50) / 1000f
        lastTick = now
        if (route != Route.DESKTOP && route != Route.GAME) return
        val width = Model.picture.first
        if (route == Route.DESKTOP) desktops.forEach { it.tick(now, seconds, width) }
        if (arrows and PadState.CROSS != 0) {
            val by = minOf(1f, 0.35f + (now - arrowsSince) / 1400f)
            val state = PadState()
            fun way(more: Int, less: Int) =
                (if (arrows and more != 0) by else 0f) - (if (arrows and less != 0) by else 0f)
            state.stick(false, way(PadState.RIGHT, PadState.LEFT), way(PadState.DOWN, PadState.UP))
            remote.pad(state, arrows and PadState.A, now)
        }
        remote.speed = Model.choices.pointer
        remote.tick(now, seconds, width)
    }

    /** A key of a remote while the PC is on the screen. Whether it is used up. */
    fun remote(event: KeyEvent): Boolean {
        changed()
        val bit = when (event.keyCode) {
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER -> PadState.A
            else -> PadState.bit(event.keyCode) and PadState.CROSS
        }
        if (bit == 0) return false
        if (event.repeatCount > 0) return true
        if (arrows and PadState.CROSS == 0) arrowsSince = SystemClock.uptimeMillis()
        arrows = if (event.action == KeyEvent.ACTION_DOWN) arrows or bit else arrows and bit.inv()
        remote.pad(PadState(), arrows and PadState.A, SystemClock.uptimeMillis())
        return true
    }

    /** The app is no longer in front, and Android says nothing about keys that are let go of. */
    fun letGo() {
        main.removeCallbacks(holding)
        desktops.forEach(Desktop::cancel)
        remote.cancel()
        Board.letGo()
        arrows = 0
        pads.indices.forEach { slot ->
            pads[slot]?.let {
                pads[slot] = Pad(it.device, it.sony, it.clicks)
                if (route == Route.GAME) send(slot, PadState())
            }
        }
    }

    /** Runs the motors. Without a pad of our own, the phone itself shakes. */
    fun rumble(index: Int, large: Int, small: Int) {
        val strength = maxOf(large, small * 2 / 3).coerceIn(0, 255)
        val device = pads.getOrNull(index)?.device?.let(InputDevice::getDevice)
        @Suppress("DEPRECATION")
        val motor = if (device == null) {
            vibrator.takeIf { Model.choices.vibrate }
        } else if (Build.VERSION.SDK_INT >= 31) {
            device.vibratorManager.defaultVibrator
        } else {
            device.vibrator
        }
        if (motor == null || !motor.hasVibrator()) return
        if (strength == 0) return motor.cancel()
        val shown = if (motor.hasAmplitudeControl()) strength else VibrationEffect.DEFAULT_AMPLITUDE
        // The PC says when to stop. Should that get lost, it ends by itself.
        motor.vibrate(VibrationEffect.createOneShot(LONGEST_RUMBLE, shown))
    }

    override fun onInputDeviceAdded(id: Int) = look()

    override fun onInputDeviceChanged(id: Int) {
        namings.remove(id)
        look()
    }

    override fun onInputDeviceRemoved(id: Int) {
        namings.remove(id)
        val slot = pads.indexOfFirst { it?.device == id }
        if (slot >= 0) {
            main.removeCallbacks(holding)
            pads[slot] = null
            desktops[slot].cancel()
            if (route == Route.BOARD) Board.letGo()
            Core.padGone(slot)
        }
        look()
    }

    companion object {
        const val GAME = "game"
        const val DESKTOP = "desktop"
        private const val LONGEST_RUMBLE = 5000L
        private const val HOLD_TIME = 800L
        private const val GUIDE_TIME = 80L

        fun actionOf(control: Int): Action {
            val usual = Desktop.usual(control)
            return Action.entries.getOrNull(Model.choices.task(DESKTOP, control, usual.ordinal)) ?: usual
        }
    }
}
