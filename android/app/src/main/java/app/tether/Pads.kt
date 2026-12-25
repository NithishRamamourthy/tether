package app.tether

import android.content.Context
import android.hardware.input.InputManager
import android.os.Build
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

    fun send(index: Int) =
        Core.pad(index, buttons, leftTrigger, rightTrigger, leftX, leftY, rightX, rightY)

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
        const val A = 0x1000
        const val B = 0x2000
        const val X = 0x4000
        const val Y = 0x8000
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

    private companion object {
        const val SONY = 0x054c

        /** In the order in which a PlayStation controller counts: square, cross, circle... */
        val COUNTED = mapOf(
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

/** The gamepads that are connected to this device. */
class RealPads(context: Context, private val vibrator: Vibrator?) : InputManager.InputDeviceListener {
    private val manager = context.getSystemService(InputManager::class.java)
    private val states = arrayOfNulls<Pair<Int, PadState>>(4)
    private val namings = HashMap<Int, Naming>()

    private fun naming(device: InputDevice) = namings.getOrPut(device.id) { Naming(device) }

    var any by mutableStateOf(false)
        private set

    init {
        manager.registerInputDeviceListener(this, null)
        look()
    }

    fun close() = manager.unregisterInputDeviceListener(this)

    private fun look() {
        any = manager.inputDeviceIds.any { isPad(InputDevice.getDevice(it)) }
    }

    private fun isPad(device: InputDevice?) = device != null && !device.isVirtual &&
        device.supportsSource(InputDevice.SOURCE_GAMEPAD) &&
        device.supportsSource(InputDevice.SOURCE_JOYSTICK)

    private fun slot(device: Int): Int {
        val known = states.indexOfFirst { it?.first == device }
        if (known >= 0) return known
        val free = states.indexOfFirst { it == null }
        if (free >= 0) states[free] = device to PadState()
        return free
    }

    /** Whether the key was a gamepad's. */
    fun key(event: KeyEvent): Boolean {
        val device = event.device
        if (!isPad(device)) return false
        val slot = slot(device.id)
        val state = states.getOrNull(slot)?.second ?: return false
        val down = event.action == KeyEvent.ACTION_DOWN
        val naming = naming(device)
        val code = naming.key(event.keyCode)
        val bit = PadState.bit(code)
        when {
            bit != 0 -> state.press(bit, down)
            // Some pads have triggers that are only on or off.
            code == KeyEvent.KEYCODE_BUTTON_L2 && naming.leftTrigger == null ->
                state.leftTrigger = if (down) 255 else 0
            code == KeyEvent.KEYCODE_BUTTON_R2 && naming.rightTrigger == null ->
                state.rightTrigger = if (down) 255 else 0
            else -> return KeyEvent.isGamepadButton(event.keyCode)
        }
        if (event.repeatCount == 0) state.send(slot)
        return true
    }

    fun motion(event: MotionEvent): Boolean {
        val device = event.device
        if (!event.isFromSource(InputDevice.SOURCE_JOYSTICK) || !isPad(device)) return false
        val slot = slot(device.id)
        val state = states.getOrNull(slot)?.second ?: return false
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
        state.send(slot)
        return true
    }

    /** Runs the motors. Without a pad of our own, the phone itself shakes. */
    fun rumble(index: Int, large: Int, small: Int) {
        val strength = maxOf(large, small * 2 / 3).coerceIn(0, 255)
        val device = states.getOrNull(index)?.first?.let(InputDevice::getDevice)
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
        val slot = states.indexOfFirst { it?.first == id }
        if (slot >= 0) {
            states[slot] = null
            Core.padGone(slot)
        }
        look()
    }

    private companion object {
        const val LONGEST_RUMBLE = 5000L
    }
}
