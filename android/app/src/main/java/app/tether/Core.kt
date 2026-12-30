package app.tether

import android.view.Surface

/** The Rust part of the app. See `crates/android/src/bridge.rs`. */
object Core {
    init {
        System.loadLibrary("tether")
    }

    /** Between the words of one piece of news. */
    const val SEPARATOR = '\u001f'

    /** Returns what went wrong, or null. */
    @JvmStatic external fun start(folder: String, key: ByteArray, name: String): String?

    /** Waits for the next piece of news. For one thread only. */
    @JvmStatic external fun next(): String?

    /** The paired devices, one per line. */
    @JvmStatic external fun devices(): String

    /** [target] is the id of a device that was found, or an address. */
    @JvmStatic external fun pair(target: String, pin: String)

    @JvmStatic external fun forget(id: String)

    /** Where a device was before: addresses or names, with commas in between. */
    @JvmStatic external fun know(id: String, addresses: String)

    /** Asks a device whether it is awake. The answer comes as news. */
    @JvmStatic external fun look(id: String)

    /** Wakes a device. How it goes comes as news. */
    @JvmStatic external fun wake(id: String)

    @JvmStatic external fun stopWaking()

    /**
     * Opens the panel of a PC and keeps it open, also after interruptions. What the PC tells and how the
     * connection does comes as news.
     */
    @JvmStatic external fun panel(id: String)

    /** Asks something of the PC, in the words of [Ask]. Lost while there is no connection. */
    @JvmStatic external fun panelSend(json: String)

    @JvmStatic external fun panelStop()

    /**
     * With a [width] and [height], the PC's screen gets that size meanwhile, or the PC gets a
     * [second] one.
     */
    @JvmStatic external fun play(
        id: String,
        surface: Surface,
        av1: Boolean,
        decoder: String,
        fps: Int,
        mbps: Int,
        audio: Boolean,
        width: Int,
        height: Int,
        second: Boolean,
        hdr: Boolean,
    ): Boolean

    /** Returns when nothing uses the surface any more. */
    @JvmStatic external fun stop()

    @JvmStatic external fun key(scan: Int, extended: Boolean, down: Boolean)

    @JvmStatic external fun text(value: String, shortcut: Boolean)

    /** 1 is the left button, 2 the right and 3 the middle one. */
    @JvmStatic external fun button(button: Int, down: Boolean)

    @JvmStatic external fun moveBy(dx: Int, dy: Int)

    /** 65535 is the right or bottom edge. */
    @JvmStatic external fun moveTo(x: Int, y: Int)

    /**
     * A finger from 0 to 9 on the PC's screen itself, with a place as in [moveTo]. The phases are
     * down, move, up and cancel, from 0 on.
     */
    @JvmStatic external fun touch(finger: Int, phase: Int, x: Int, y: Int)

    /** The [bits] are as in [Stylus.bits], the [pressure] goes to 1024, and the tilts are in degrees. */
    @JvmStatic external fun pen(bits: Int, pressure: Int, tiltX: Int, tiltY: Int, x: Int, y: Int)

    /** 120 per notch; positive is up, or right. */
    @JvmStatic external fun wheel(horizontal: Boolean, delta: Int)

    /** Shows another screen of the PC, counted from zero. */
    @JvmStatic external fun show(display: Int)

    /** Lets the PC hear this device's microphone, for which Android has to have the permission. */
    @JvmStatic external fun speak(on: Boolean)

    @JvmStatic external fun releaseAll()

    /** Everything as XInput has it. */
    @JvmStatic external fun pad(
        index: Int,
        buttons: Int,
        leftTrigger: Int,
        rightTrigger: Int,
        leftX: Int,
        leftY: Int,
        rightX: Int,
        rightY: Int,
    )

    @JvmStatic external fun padGone(index: Int)

    /**
     * Before each picture of this display, which takes a new one at [deadline] and every [period]
     * before and after. All in nanoseconds, as from [System.nanoTime].
     */
    @JvmStatic external fun refreshed(now: Long, deadline: Long, period: Long)

    /** Shape in the upper 32 bits, then x and y in 16 bits each. Zero if there is none to draw. */
    @JvmStatic external fun cursor(): Long

    /** Width, height, the point that clicks, and the pixels. */
    @JvmStatic external fun shape(id: Int): IntArray?

    /** Frames and megabits per second, delay in all, delay on this device, round trip. */
    @JvmStatic external fun stats(): FloatArray?
}
