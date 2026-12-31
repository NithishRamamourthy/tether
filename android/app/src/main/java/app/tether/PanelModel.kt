package app.tether

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import java.io.File
import java.util.concurrent.Executors

/** How it stands with the PC. */
enum class Link { CONNECTING, CONNECTED, OLD, OFF, UNPAIRED, GONE }

/** Something to fill in, over the pages. */
sealed interface Sheet {
    data object City : Sheet
    data object NewTimer : Sheet
    data class Note(val widget: String) : Sheet
    data class OnePage(val page: String) : Sheet
}

/** The last minute of the readings, in percent. Null is what the PC does not know. */
data class History(val gpu: List<Float?> = emptyList(), val cpu: List<Float?> = emptyList(), val memory: List<Float?> = emptyList()) {
    fun with(stats: Stats) = History(
        gpu.and(stats.gpu),
        cpu.and(stats.cpu),
        memory.and(stats.memory?.percent),
    )

    private fun List<Float?>.and(value: Int?) = takeLast(LENGTH - 1) + value?.toFloat()

    companion object {
        const val LENGTH = 60
    }
}

/** What the panel shows. Changed on the main thread only. */
object PanelModel {
    private val main = Handler(Looper.getMainLooper())
    private val disk = Executors.newSingleThreadExecutor { Thread(it, "panel").apply { isDaemon = true } }
    private lateinit var file: File

    var link by mutableStateOf(Link.CONNECTING)
        private set

    /** What the PC side has to say about the [link]. May be empty. */
    var words by mutableStateOf("")
        private set

    /** Something that the user wanted did not work. */
    var failed by mutableStateOf<String?>(null)
    private val told = mutableStateMapOf<Topic, Told<Any>>()
    var history by mutableStateOf(History())
        private set

    var layout by mutableStateOf(Arrange.usual())
        private set
    var editing by mutableStateOf(false)
    var sheet by mutableStateOf<Sheet?>(null)
    val covers = Covers()

    /** The id of the game that is chosen. */
    var game by mutableStateOf<String?>(null)

    /** Counts up with each connection, because what was asked before is not answered any more. */
    var connection by mutableIntStateOf(0)
        private set
    private var pc: Pc? = null
    private var last: Pc? = null
    private var watched = emptySet<Topic>()
    private val left = mutableMapOf<Topic, Long>()
    private var gameStarted = false

    /** The connection stays a moment longer, although nobody looks any more. */
    private var hanging = false
    private val paces = mutableMapOf<String, Pace>()
    private val hangUp = Runnable {
        hanging = false
        Core.panelStop()
    }

    fun load(context: Context) {
        file = File(context.noBackupFilesDir, "panel.json")
        val text = runCatching { file.readText() }.getOrNull() ?: return
        layout = Arrange.load(text) ?: return
    }

    fun change(new: Layout) {
        if (new == layout) return
        layout = new
        disk.execute {
            // Whole or not at all, even if the battery dies.
            val temporary = File(file.path + ".new")
            runCatching {
                temporary.writeText(Arrange.save(new))
                temporary.renameTo(file)
            }
        }
    }

    fun start(pc: Pc) {
        failed = null
        main.removeCallbacks(hangUp)
        val still = hanging && last == pc
        hanging = false
        if (last != pc) clear()
        this.pc = pc
        last = pc
        // It does nothing if the connection is still there, and then there is no news either.
        if (!still) link = Link.CONNECTING
        main.postDelayed({
            state("connected", "")
            val games = (1..30).joinToString(",") { """{"id":"steam:$it","name":"Made-up game $it","store":"${if (it == 2) "Epic" else "Steam"}","picture":null}""" }
            hear("""{"games":[$games]}""")
        }, 1500)
        if (still) watch(watched)
    }

    fun stop() {
        pc = null
        paces.clear()
        val now = SystemClock.elapsedRealtime()
        for (topic in watched) left[topic] = now
        // Otherwise the wish to start a game would be cut off on its way.
        hanging = gameStarted
        if (gameStarted) main.postDelayed(hangUp, 2000) else hangUp.run()
        gameStarted = false
    }

    private fun clear() {
        told.clear()
        history = History()
    }

    @Suppress("UNCHECKED_CAST")
    fun <T> of(topic: Topic): Told<T> = (told[topic] ?: Told.Waiting) as Told<T>

    fun watch(topics: Set<Topic>) {
        val now = SystemClock.elapsedRealtime()
        for (topic in watched - topics) left[topic] = now
        for (topic in topics - watched) if (now - (left[topic] ?: now) > OLD) forget(topic)
        watched = topics
        if (link == Link.CONNECTED) Core.panelSend(Ask.watch(topics))
    }

    /** What it was long ago would pass for how it is now. */
    private fun forget(topic: Topic) {
        if (topic == Topic.GAMES || topic == Topic.KEYS) return
        told.remove(topic)
        if (topic == Topic.STATS) history = History()
    }

    /** The hills move on every second, also while the readings stay the same. */
    fun tick() {
        val stats = of<Stats>(Topic.STATS)
        if (link == Link.CONNECTED && stats is Told.Here) history = history.with(stats.value)
    }

    fun ask(request: String) {
        android.util.Log.i("TRY", "ask $request")
    }

    /** For sliders. [slider] tells them apart. */
    fun askOften(slider: String, request: String) = paces.getOrPut(slider) {
        Pace(100, SystemClock::elapsedRealtime, { after, what -> main.postDelayed(what, after) }, ::ask)
    }.offer(request)

    fun playHere(game: Game) {
        val pc = pc ?: return
        ask(Ask.game(game.id))
        gameStarted = true
        Model.play(pc, true)
    }

    /** News from the Rust side, on the thread that waits for it. Reading a picture takes a moment. */
    fun hear(json: String) {
        when (val update = readUpdate(json, SystemClock.elapsedRealtime())) {
            null -> Unit
            is Update.Picture -> covers.read(update) { main.post(it) }
            is Update.State -> main.post { if (pc != null) take(update) }
            is Update.Failed -> main.post {
                val words = Model.sentence(update.words)
                if (Model.screen is Screen.Play) Model.note = words else failed = words
            }
        }
    }

    private fun take(update: Update.State) {
        val first = update.topic == Topic.STATS && told[Topic.STATS] !is Told.Here<*>
        told[update.topic] = update.told
        if (first) tick()
    }

    fun state(word: String, words: String) {
        val now = when (word) {
            "connected" -> Link.CONNECTED
            "old" -> Link.OLD
            "off" -> Link.OFF
            "unpaired" -> Link.UNPAIRED
            "gone" -> Link.GONE
            // It tries again and again. The page must not flicker meanwhile.
            else -> if (link == Link.CONNECTED) Link.CONNECTING else link
        }
        if (now != Link.CONNECTED && now != Link.CONNECTING) clear()
        if (word != "connecting") this.words = words
        link = now
        if (now == Link.CONNECTED) {
            connection++
            covers.askAgain()
            Core.panelSend(Ask.watch(watched))
        }
    }

    /** After this many milliseconds without news, what a topic told is old. */
    private const val OLD = 5000L
}

/** Pictures of games and albums. Only as many as fit into a fixed share of the memory. */
class Covers {
    private class Kept(val picture: ImageBitmap?, val bytes: Int)

    private val kept = mutableStateMapOf<String, Kept>()
    private val order = LinkedHashSet<String>()
    private val asked = mutableSetOf<String>()

    /** Null while it is on its way, or if there is none. */
    operator fun get(name: String): ImageBitmap? = kept[name]?.picture

    /** Asks for a picture, unless it is here or was asked for already. */
    fun want(name: String) {
        if (kept[name] != null) {
            order.remove(name)
            order.add(name)
        } else if (PanelModel.link == Link.CONNECTED && asked.add(name)) {
            PanelModel.ask(Ask.picture(name))
        }
    }

    fun askAgain() = asked.clear()

    /** Called away from the main thread, and gives the result to it with [post]. */
    fun read(update: Update.Picture, post: (() -> Unit) -> Unit) {
        val picture = update.data?.let { runCatching { decode(Base64.decode(it, Base64.DEFAULT)) }.getOrNull() }
        post {
            // Only what was asked for, so that nothing can fill the memory.
            if (asked.remove(update.name)) keep(update.name, picture)
        }
    }

    private fun decode(bytes: ByteArray): Bitmap? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        if (options.outWidth <= 0 || options.outHeight <= 0) return null
        var by = 1
        while (options.outWidth / (by * 2) >= SIDE && options.outHeight / (by * 2) >= SIDE) by *= 2
        // A small file can still hold a huge picture.
        if (options.outWidth.toLong() / by * (options.outHeight / by) > 4_000_000) return null
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = by })
    }

    private fun keep(name: String, picture: Bitmap?) {
        kept[name] = Kept(picture?.asImageBitmap(), picture?.byteCount ?: 0)
        order.remove(name)
        order.add(name)
        while (order.size > MOST || order.size > 1 && kept.values.sumOf(Kept::bytes) > BYTES) {
            val oldest = order.first()
            order.remove(oldest)
            kept.remove(oldest)
        }
    }

    private companion object {
        const val SIDE = 300
        const val MOST = 300
        const val BYTES = 48 shl 20
    }
}
