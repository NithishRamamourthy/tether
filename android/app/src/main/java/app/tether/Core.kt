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

    /** Asks the network again which devices are there. */
    @JvmStatic external fun search()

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
        /** Where pictures from the PC's clipboard go. Empty if it is not shared. */
        clipboard: String,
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

    /** Offers a text to the PC's clipboard. An empty one says that nothing new was copied here. */
    @JvmStatic external fun copyText(value: String)

    /** Offers a PNG file, which is no longer needed afterwards. */
    @JvmStatic external fun copyPicture(path: String)

    /** Shows only the window that is in front on the PC, or the whole screen again. */
    @JvmStatic external fun oneWindow(on: Boolean)

    /** Lets the PC hear this device's microphone, for which Android has to have the permission. */
    @JvmStatic external fun speak(on: Boolean)

    @JvmStatic external fun releaseAll()

    /** Six digits for another device to pair with this one. They work once and for two minutes. */
    @JvmStatic external fun showPin(): String?

    @JvmStatic external fun hidePin()

    /** What a QR code says that goes with the digits of [showPin]. */
    @JvmStatic external fun offer(pin: String): String?

    /** What a QR code says with which a phone can bring this device the code of a PC. */
    @JvmStatic external fun showRequest(): String?

    @JvmStatic external fun hideRequest()

    /** The squares of a QR code, row by row, where 1 is dark. */
    @JvmStatic external fun code(value: String): ByteArray?

    /**
     * 1 if this is the code of a device to pair with. Then that is done, for this device or for the one
     * that showed the [request]. 2 if it is such a request itself, and 0 if it is something else.
     */
    @JvmStatic external fun scanned(request: String, value: String): Int

    /** Lets devices on this network find this one, as a "phone" or "tv", or no longer. */
    @JvmStatic external fun announce(kind: String)

    /** The ids of those that may control this device, with commas in between. */
    @JvmStatic external fun mayControl(ids: String)

    /** The size of the screen while [Hands] can work on it. Zero ends that. */
    @JvmStatic external fun hands(width: Int, height: Int)

    /**
     * Makes this device the remote of another one, also after interruptions, until it is called with
     * nothing. What is typed and pointed at then goes there. How it goes comes as news.
     */
    @JvmStatic external fun remote(id: String)

    /** Shows this device's own screen to the paired one with this id. See [Showing]. */
    @JvmStatic external fun showScreen(id: String, width: Int, height: Int)

    @JvmStatic external fun screenTurned(width: Int, height: Int)

    /** The reason is for the user of the PC. Empty if the user here has ended it. */
    @JvmStatic external fun hideScreen(why: String)

    /** Where to draw, once for each `draw` in the news. */
    @JvmStatic external fun screenSurface(): Surface?

    /** 16 bits, 48 kHz, left and right in turn. */
    @JvmStatic external fun screenSound(samples: ShortArray, count: Int)

    /** Everything as XInput has it. Games see a PlayStation controller if [playstation] and the PC can do that. */
    @JvmStatic external fun pad(
        index: Int,
        buttons: Int,
        leftTrigger: Int,
        rightTrigger: Int,
        leftX: Int,
        leftY: Int,
        rightX: Int,
        rightY: Int,
        playstation: Boolean,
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
