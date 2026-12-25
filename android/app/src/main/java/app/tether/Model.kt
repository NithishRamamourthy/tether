package app.tether

import android.content.Context
import android.content.SharedPreferences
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
    data object Pair : Screen
    data object Settings : Screen
    data object MoveButtons : Screen
    data class Play(val pc: Pc) : Screen
}

sealed interface Pairing {
    data object Idle : Pairing
    data object Busy : Pairing
    data class Failed(val reason: String) : Pairing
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
    var measure by flag("measure", false)

    /** Zero lets the PC decide. */
    var mbps by count("mbps", 0)

    /** Zero stands for as many as the display can show. */
    var fps by count("fps", 0)
    var speed by number("speed", 1f)

    /** A tap clicks where it lands, instead of moving the mouse like a trackpad. */
    var direct by flag("direct", false)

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

    fun forget(id: String) = store.edit { remove("at.$id") }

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

    var screen by mutableStateOf<Screen>(Screen.Home)
    var devices by mutableStateOf(listOf<Pc>())
        private set

    /** The devices on this network that announce themselves, by id. */
    val found = mutableStateMapOf<String, Pc>()
    var pairing by mutableStateOf<Pairing>(Pairing.Idle)

    /** Something went wrong. */
    var problem by mutableStateOf<String?>(null)

    /** What is going on until the picture is there. Null while it is. */
    var status by mutableStateOf<String?>(null)
    var note by mutableStateOf<String?>(null)

    /** Sideways for playing. Otherwise it is a trackpad, however the phone is held. */
    var game by mutableStateOf(true)
    var typing by mutableStateOf(false)
    var panel by mutableStateOf(false)

    /** The size of the PC's screen. */
    var picture by mutableStateOf(1920 to 1080)

    /** Counts up when a new last picture was saved. */
    var pictures by mutableIntStateOf(0)
        private set

    /** The id of the PC that is being woken from the home screen. */
    var waking by mutableStateOf<String?>(null)
        private set

    /** PCs that answered, although they are not on this network. */
    val awake = mutableStateMapOf<String, Boolean>()
    var onRumble: (pad: Int, large: Int, small: Int) -> Unit = { _, _, _ -> }

    val chosen: Pc?
        get() = devices.find { it.id == choices.last } ?: devices.firstOrNull()

    private var started = false

    fun start(context: Context) {
        if (started) return
        started = true
        val app = context.applicationContext
        folder = app.noBackupFilesDir
        choices = Choices(app.getSharedPreferences("choices", Context.MODE_PRIVATE))
        val name = Global.getString(app.contentResolver, Global.DEVICE_NAME) ?: Build.MODEL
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
        val main = Handler(Looper.getMainLooper())
        thread(name = "news", isDaemon = true) {
            while (true) {
                val news = Core.next() ?: break
                main.post { hear(news.split(Core.SEPARATOR)) }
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
                if (devices.any { it.id == news[1] }) choices.seenAt(news[1], news[3].split(','))
            }
            "lost" -> found.remove(news[1])
            "paired" -> {
                choices.seenAt(news[1], news[3].split(','))
                choices.last = news[1]
                readDevices()
                pairing = Pairing.Idle
                problem = null
                if (screen == Screen.Pair) screen = Screen.Home
            }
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
            "silent" -> awake.remove(news[1])
            "asleep" -> {
                waking = null
                problem = sentence(news[2])
            }
            "size" -> picture = news[1].toInt() to news[2].toInt()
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

    fun play(pc: Pc, game: Boolean) {
        this.game = game
        waking = null
        problem = null
        note = null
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

    /** Rust's errors are parts of sentences. */
    private fun sentence(text: String) =
        text.replaceFirstChar(Char::uppercase).trimEnd('.') + "."
}
