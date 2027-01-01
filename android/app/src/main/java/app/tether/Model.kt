package app.tether

import android.app.UiModeManager
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Bitmap
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings.Global
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import kotlin.concurrent.thread
import kotlin.properties.ReadWriteProperty
import kotlin.reflect.KProperty

data class Pc(val id: String, val name: String)

sealed interface Screen {
    data object Home : Screen

    /** The games of Steam on the PC. Only on TVs. */
    data object Steam : Screen
    data object Pair : Screen
    data object Settings : Screen
    data object Controller : Screen
    data object MoveButtons : Screen

    /** Pairs others with this device, and says what they may do here. */
    data object Others : Screen
    data class Remote(val tv: Pc) : Screen
    data class Play(val pc: Pc) : Screen
    data class Panel(val pc: Pc) : Screen
}

sealed interface Pairing {
    data object Idle : Pairing
    data object Busy : Pairing
    data class Failed(val reason: String) : Pairing

    /** Another device has got the code that was scanned for it. */
    data object Passed : Pairing
}

/** What the user chose. Every change is kept. */
class Choices(private val store: SharedPreferences) {
    /** The controls lie over the picture, instead of around it. */
    var over by flag("over", false)
    /** The gamepad on the screen, and its two sticks. */
    var showPad by flag("gamepad", true)
    var sticks by flag("sticks", true)
    var vibrate by flag("vibrate", true)
    var padSize by number("pad-size", 1f)
    var padSolid by number("pad-solid", 0.65f)
    var sound by flag("sound", true)
    var keepPicture by flag("picture", true)

    /** Share the clipboard with the PC that is shown. See [Clip]. */
    var clip by flag("clip", true)

    /** When the last copy that went to a PC was made. */
    var sentClip
        get() = store.getLong("sent-clip", -1)
        set(time) = store.edit { putLong("sent-clip", time) }

    /** Ask for the owner of the phone before anything else. See [Lock]. */
    var lock by flag("lock", true)
    var measure by flag("measure", false)

    /** Zero lets the PC decide. */
    var mbps by count("mbps", 0)

    /** Zero stands for as many as the display can show. */
    var fps by count("fps", 0)
    var speed by number("speed", 1f)

    /** A tap clicks where it lands, instead of moving the mouse like a trackpad. */
    var direct by flag("direct", false)

    /** Every finger touches the PC's screen itself, if the PC can do that. */
    var fingers by flag("fingers", false)

    /** The PC's screen gets the size of this TV while it is shown here. */
    var match by flag("match", false)
    var hdr by flag("hdr", false)

    /** Games see a PlayStation controller as what it is, and not as one for the Xbox. */
    var playstation by flag("playstation", true)

    /** How far a stick has to go before it counts. */
    var dead by number("dead", 0f)

    /** The mouse pointer, moved by a stick. */
    var pointer by number("pointer", 1f)

    /** Counts up when a button gets another task. */
    var changes by mutableIntStateOf(0)
        private set

    /** What a button of a controller does in the [mode]: a number that the mode understands. */
    fun task(mode: String, control: Int, usual: Int) = store.getInt("task.$mode.$control", usual)

    fun give(mode: String, control: Int, task: Int) {
        store.edit { putInt("task.$mode.$control", task) }
        changes++
    }

    fun usualTasks(mode: String) {
        store.edit { store.all.keys.filter { it.startsWith("task.$mode.") }.forEach { remove(it) } }
        changes++
    }

    /** Where the user moved a control to, relative to its usual place, in the units of the pad. */
    fun moved(layout: String, control: String): Pair<Float, Float> {
        val text = store.getString("moved.$layout.$control", null) ?: return 0f to 0f
        val (x, y) = text.split(' ').mapNotNull(String::toFloatOrNull).takeIf { it.size == 2 }
            ?: return 0f to 0f
        return x to y
    }

    fun move(layout: String, control: String, x: Float, y: Float) =
        store.edit { putString("moved.$layout.$control", "$x $y") }

    fun putBack(layout: String) = store.edit {
        store.all.keys.filter { it.startsWith("moved.$layout.") }.forEach { remove(it) }
    }

    fun addresses(id: String): Set<String> = store.getStringSet("at.$id", null) ?: emptySet()

    /** Remembers the newest few, because a PC can be at home on several networks. */
    fun seenAt(id: String, addresses: List<String>) {
        val all = (addresses + addresses(id)).distinct().take(8).toSet()
        store.edit { putStringSet("at.$id", all) }
        Core.know(id, all.joinToString(","))
    }

    fun forget(id: String) {
        store.edit { for (name in listOf("at", "kind")) remove("$name.$id") }
        letControl(id, false)
    }

    /** "laptop", "desktop", "phone" or "tv". Older versions on a PC do not tell. */
    fun kind(id: String) = store.getString("kind.$id", null)

    fun isA(id: String, kind: String) {
        if (kind(id) != kind) store.edit { putString("kind.$id", kind) }
    }

    /** Those that may control this device. */
    var control by mutableStateOf(store.getStringSet("control", null)?.toSet() ?: emptySet())
        private set

    fun letControl(id: String, on: Boolean) {
        control = if (on) control + id else control - id
        store.edit { putStringSet("control", control) }
        Core.mayControl(control.joinToString(","))
        Model.announce()
    }

    private var lastState by mutableStateOf(store.getString("last", null))

    /** The PC that was used last. */
    var last: String?
        get() = lastState
        set(id) {
            lastState = id
            store.edit { putString("last", id) }
        }

    private fun SharedPreferences.edit(change: SharedPreferences.Editor.() -> Unit) =
        edit().apply(change).apply()

    private fun flag(name: String, usual: Boolean) = object : ReadWriteProperty<Any?, Boolean> {
        var state by mutableStateOf(store.getBoolean(name, usual))
        override fun getValue(thisRef: Any?, property: KProperty<*>) = state
        override fun setValue(thisRef: Any?, property: KProperty<*>, value: Boolean) {
            state = value
            store.edit { putBoolean(name, value) }
        }
    }

    private fun number(name: String, usual: Float) = object : ReadWriteProperty<Any?, Float> {
        var state by mutableFloatStateOf(store.getFloat(name, usual))
        override fun getValue(thisRef: Any?, property: KProperty<*>) = state
        override fun setValue(thisRef: Any?, property: KProperty<*>, value: Float) {
            state = value
            store.edit { putFloat(name, value) }
        }
    }

    private fun count(name: String, usual: Int) = object : ReadWriteProperty<Any?, Int> {
        var state by mutableIntStateOf(store.getInt(name, usual))
        override fun getValue(thisRef: Any?, property: KProperty<*>) = state
        override fun setValue(thisRef: Any?, property: KProperty<*>, value: Int) {
            state = value
            store.edit { putInt(name, value) }
        }
    }
}

/** What the interface shows. Changed on the main thread only. */
object Model {
    lateinit var choices: Choices
        private set
    private lateinit var folder: File
    private lateinit var app: Context

    var screen by mutableStateOf<Screen>(Screen.Home)
    var devices by mutableStateOf(listOf<Pc>())
        private set

    /** Those that have a screen to show here. */
    val pcs get() = devices.filter { choices.kind(it.id).let { kind -> kind != "phone" && kind != "tv" } }
    val tvs get() = devices.filter { choices.kind(it.id) == "tv" }

    /** Counts up when a device has paired with this one. */
    var joins by mutableIntStateOf(0)
        private set

    /** How it goes with the device that this one is the remote of. */
    var remote by mutableStateOf<Pair<String, String>?>(null)

    /** The page is open on which others pair with this device. */
    var open = false
        set(value) {
            field = value
            announce()
        }

    /** Others see this device only while they can do something with it. */
    fun announce() {
        val seen = open || Showing.to != null || Hands.running != null && choices.control.isNotEmpty()
        Core.announce(if (!seen) "" else if (tv) "tv" else "phone")
    }

    /** The devices on this network that announce themselves, by id. */
    val found = mutableStateMapOf<String, Pc>()
    var pairing by mutableStateOf<Pairing>(Pairing.Idle)

    /** What the found ones are, by id. */
    val kinds = mutableMapOf<String, String>()

    /** The version of a paired PC, if it is newer than this app. */
    var newer by mutableStateOf<String?>(null)

    /** Something went wrong. */
    var problem by mutableStateOf<String?>(null)

    /** What is going on until the picture is there. Null while it is. */
    var status by mutableStateOf<String?>(null)
    var note by mutableStateOf<String?>(null)

    /** Which screen of the PC is shown, counted from zero, and how many there are. */
    var displays by mutableStateOf(0 to 1)

    /** The PC takes fingers and pens, and not only a mouse. */
    var touches by mutableStateOf(false)

    /** The PC can show a single window, and does now. */
    var hasWindows by mutableStateOf(false)
    var oneWindow by mutableStateOf(false)

    /** The PC can show games a PlayStation controller. */
    var hasPlaystation by mutableStateOf(false)
        private set

    /** The PC has a virtual microphone, which this device's can speak through. */
    var hears by mutableStateOf(false)

    /** It does so now. Never by itself, so it is off again after each session. */
    var speaks by mutableStateOf(false)
        private set

    fun speak(on: Boolean) {
        speaks = on
        Core.speak(on)
    }

    /** Only a part of the PC's screen is seen, but larger. */
    var zoomed by mutableStateOf(false)

    /** Sideways for playing. Otherwise it is a trackpad, however the phone is held. */
    var game by mutableStateOf(true)

    /** A controller works as mouse and keyboard, instead of as a gamepad for games. */
    var desktop by mutableStateOf(false)

    /** The PC shows a screen of its own here, beside the one that it has. */
    var second = false
        private set

    /** A finger is where it touches. A monitor of one's own is touched like that anyway. */
    val direct get() = choices.direct || second
    var typing by mutableStateOf(false)
    var panel by mutableStateOf(false)

    /** A controller or remote opened the panel, so going back closes it again. */
    var calmPanel by mutableStateOf(false)

    /** This is a TV, so everything has to work without touch. */
    var tv = false
        private set

    val route: Route
        get() = when {
            Board.open -> Route.BOARD
            screen !is Screen.Play || panel -> Route.MENU
            desktop -> Route.DESKTOP
            else -> Route.GAME
        }

    fun openPanel(calm: Boolean) {
        calmPanel = calm || tv
        panel = true
    }

    /** The pages of the TV, in the order of their names at the top. */
    val tabs = listOf(Screen.Home to "Home", Screen.Steam to "Steam", Screen.Controller to "Controller", Screen.Settings to "Settings")

    fun turn(by: Int) {
        val now = tabs.indexOfFirst { it.first == screen }
        if (tv && now >= 0) screen = tabs[(now + by).coerceIn(tabs.indices)].first
    }

    /** Where the user came from when they began to play, and will want to be again. */
    var before: Screen = Screen.Home
        private set

    /** The size of the PC's screen. */
    var picture by mutableStateOf(1920 to 1080)

    /** Counts up when a new last picture was saved. */
    var pictures by mutableIntStateOf(0)
        private set

    /** The id of the PC that is being woken from the home screen. */
    var waking by mutableStateOf<String?>(null)
        private set

    /** Whether a PC answered when it was asked. One that was not asked yet is not in it. */
    val awake = mutableStateMapOf<String, Boolean>()

    /** Known to be asleep, or somewhere else, and not only not asked yet. */
    fun sleeps(pc: Pc?) = pc != null && pc.id !in found && awake[pc.id] == false
    /** The PC waits to hear what was copied here. */
    var onClip: () -> Unit = {}
    var onRumble: (pad: Int, large: Int, small: Int) -> Unit = { _, _, _ -> }

    val chosen: Pc?
        get() = pcs.run { find { it.id == choices.last } ?: firstOrNull() }

    private var started = false

    fun start(context: Context) {
        if (started) return
        started = true
        app = context.applicationContext
        folder = app.noBackupFilesDir
        tv = app.packageManager.hasSystemFeature(PackageManager.FEATURE_LEANBACK) ||
            app.getSystemService(UiModeManager::class.java).currentModeType == Configuration.UI_MODE_TYPE_TELEVISION
        choices = Choices(app.getSharedPreferences("choices", Context.MODE_PRIVATE))
        if (!tv) {
            PanelModel.load(app)
            Weather.load(app)
            Timers.load(app)
        }
        val name = (Global.getString(app.contentResolver, Global.DEVICE_NAME) ?: Build.MODEL) + " (0.4.12 test)"
        val key = try {
            Secret.key(app)
        } catch (error: Exception) {
            problem = "Android could not open this app's key: ${error.message}"
            return
        }
        problem = Core.start(File(folder, "store").path, key, name)?.let(::sentence)
        if (problem != null) return
        readDevices()
        for (pc in devices) Core.know(pc.id, choices.addresses(pc.id).joinToString(","))
        Core.mayControl(choices.control.joinToString(","))
        val main = Handler(Looper.getMainLooper())
        thread(name = "news", isDaemon = true) {
            while (true) {
                val news = Core.next() ?: break
                if (news.startsWith(PANEL)) PanelModel.hear(news.substring(PANEL.length)) else main.post { hear(news.split(Core.SEPARATOR)) }
            }
        }
    }

    private fun readDevices() {
        devices = Core.devices().lines().filter(String::isNotEmpty).map {
            val (id, name) = it.split(Core.SEPARATOR, limit = 2)
            Pc(id, name)
        }
    }

    private fun hear(news: List<String>) {
        when (news[0]) {
            "found" -> {
                found[news[1]] = Pc(news[1], news[2])
                news.getOrNull(5)?.ifEmpty { null }?.let { kinds[news[1]] = it }
                if (devices.any { it.id == news[1] }) {
                    choices.seenAt(news[1], news[3].split(','))
                    news.getOrNull(4)?.ifEmpty { null }?.let { newer = it }
                    news.getOrNull(5)?.ifEmpty { null }?.let { choices.isA(news[1], it) }
                }
            }
            "lost" -> found.remove(news[1])
            "paired" -> {
                choices.seenAt(news[1], news[3].split(','))
                kinds[news[1]]?.let { choices.isA(news[1], it) }
                readDevices()
                if (pcs.any { it.id == news[1] }) choices.last = news[1]
                pairing = Pairing.Idle
                problem = null
                if (screen == Screen.Pair) screen = Screen.Home
            }
            // Somebody has typed the digits that this device showed, so they are to control it.
            "joined" -> {
                // A PC that was not found yet must not be taken for a phone, or it could not be shown here.
                val kind = kinds[news[1]] ?: "phone".takeIf { tv }
                if (choices.kind(news[1]) == null && kind != null) choices.isA(news[1], kind)
                choices.letControl(news[1], true)
                readDevices()
                joins++
            }
            "remote" -> remote = news[1] to news[2]
            "hand" -> Hands.running?.take(news.drop(1))
            "draw", "hear", "watched" -> Showing.take(news)
            "handed" -> pairing = Pairing.Busy
            "passed" -> pairing = Pairing.Passed
            "unpaired" -> pairing = Pairing.Failed(sentence(news[1]))
            "connected" -> {
                choices.seenAt(news[1], news[3].split(','))
                choices.last = news[1]
                status = "Waiting for the picture"
            }
            "waking" -> status = "Waking the PC. This can take a minute."
            "awake" -> {
                awake[news[1]] = true
                if (waking == news[1]) waking = null
            }
            "silent" -> awake[news[1]] = false
            "asleep" -> {
                waking = null
                problem = sentence(news[2])
            }
            "panel-state" -> PanelModel.state(news[1], news.getOrElse(2) { "" })
            "size" -> picture = news[1].toInt() to news[2].toInt()
            "displays" -> displays = news[1].toInt() to news[2].toInt()
            "clip" -> if (screen is Screen.Play) onClip()
            // A text may hold anything.
            "clip-text" -> Clip.arrived(app, news.drop(1).joinToString(Core.SEPARATOR.toString()))
            "clip-picture" -> Clip.arrived(app, File(news[1]))
            "clip-long" -> Clip.tooLong(app)
            "one-window" -> oneWindow = news[1] == "1"
            "abilities" -> {
                touches = news[1] == "1"
                hears = news[2] == "1"
                hasWindows = news[3] == "1"
                hasPlaystation = news[4] == "1"
                // After a pause the connection is a new one.
                if (speaks) Core.speak(hears)
            }
            "shown" -> status = null
            "lost-connection" -> status = "Connection lost, trying again"
            "note" -> note = news[1]
            "no-gamepad" -> note = if (news[1] == "missing") {
                "Games cannot see the gamepad yet. Tether on the PC shows where to get the driver."
            } else {
                "The gamepad driver on the PC did not accept the gamepad."
            }
            "rumble" -> onRumble(news[1].toInt(), news[2].toInt(), news[3].toInt())
            "ended" -> if (screen is Screen.Play) {
                problem = sentence(news[1])
                screen = Screen.Home
            }
        }
    }

    fun wake(pc: Pc) {
        problem = null
        waking = pc.id
        Core.wake(pc.id)
    }

    fun stopWaking() {
        waking = null
        Core.stopWaking()
    }

    fun play(pc: Pc, game: Boolean, desktop: Boolean = false, second: Boolean = false) {
        this.game = game
        this.desktop = desktop
        this.second = second
        before = if (screen is Screen.Panel || screen == Screen.Steam) screen else Screen.Home
        Board.close()
        waking = null
        problem = null
        note = null
        displays = 0 to 1
        touches = false
        hears = false
        hasWindows = false
        hasPlaystation = false
        oneWindow = false
        speaks = false
        zoomed = false
        typing = false
        panel = false
        status = "Connecting"
        choices.last = pc.id
        screen = Screen.Play(pc)
    }

    fun forget(pc: Pc) {
        Core.forget(pc.id)
        choices.forget(pc.id)
        pictureOf(pc.id).delete()
        readDevices()
    }

    fun pictureOf(id: String) = File(folder, "last-$id.jpg")

    /** Keeps what was on the PC's screen, on this device only. */
    fun savePicture(id: String, picture: Bitmap) {
        val file = pictureOf(id)
        thread {
            file.outputStream().use { picture.compress(Bitmap.CompressFormat.JPEG, 85, it) }
            Handler(Looper.getMainLooper()).post { pictures++ }
        }
    }

    fun deletePictures() {
        folder.listFiles { file -> file.name.startsWith("last-") }?.forEach(File::delete)
        pictures++
    }

    private const val PANEL = "panel${Core.SEPARATOR}"

    /** Rust's errors are parts of sentences. */
    fun sentence(text: String) =
        text.replaceFirstChar(Char::uppercase).trimEnd('.') + "."
}
