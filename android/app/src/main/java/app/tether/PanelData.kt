package app.tether

import org.json.JSONArray
import org.json.JSONObject

// What the PC tells the panel. See `crates/panel/MESSAGES.md`. Whatever is unknown is null here, and
// is left out on the screen: a zero would be a lie.

/** The parts of the panel that need the PC. The words are those of the messages. */
enum class Topic(val word: String) {
    STATS("stats"), MEDIA("media"), VOLUME("volume"), KEYS("keys"), GAMES("games"), AI("ai"), DISCORD("discord"),
}

/** What is known about a topic. */
sealed interface Told<out T> {
    /** The PC has not said anything yet. */
    data object Waiting : Told<Nothing>

    /** There is nothing, such as no music. */
    data object Nothing : Told<kotlin.Nothing>

    /** The user forbade it on the PC. */
    data object Off : Told<kotlin.Nothing>
    data class Here<T>(val value: T) : Told<T>
}

data class Share(val used: Long, val total: Long) {
    val percent get() = (used * 100.0 / total).toInt().coerceIn(0, 100)
}

data class Stats(
    val cpu: Int?,
    val gpu: Int?,
    val gpuTemperature: Int?,
    val memory: Share?,
    val diskBusy: Int?,
    val disk: Share?,
    val down: Long?,
    val up: Long?,
)

data class Named(val id: String, val name: String)

data class Media(
    val player: String?,
    val players: List<Named>,
    val title: String,
    val artist: String,
    val playing: Boolean,
    val position: Long?,
    val length: Long?,
    val canSeek: Boolean,
    val canNext: Boolean,
    val canPrevious: Boolean,
    val picture: String?,
    /** When this arrived, on this device's clock. */
    val at: Long,
) {
    /** Where the music is by now. It goes on without further messages. */
    fun positionAt(now: Long): Long? {
        val then = position ?: return null
        val on = if (playing) then + maxOf(0, now - at) else then
        return on.coerceIn(0, maxOf(0, length ?: Long.MAX_VALUE))
    }
}

data class Level(val percent: Int, val muted: Boolean)
data class AppLevel(val id: String, val name: String, val level: Level)
data class Volume(val output: Level?, val apps: List<AppLevel>, val microphoneMuted: Boolean?)

data class Shortcut(val id: String, val name: String, val icon: String)
data class Shortcuts(val keys: List<Shortcut>, val lock: Boolean, val power: Boolean)

data class Game(val id: String, val name: String, val store: String, val picture: String?)

/** [resets] is in seconds since 1970. */
data class Limit(val name: String, val percent: Int?, val resets: Long?)
data class Usage(val limits: List<Limit>, val read: Long?, val note: String?)
data class Session(val name: String, val tool: String, val state: String)
data class Ai(val claude: Usage?, val codex: Usage?, val sessions: List<Session>)

data class Person(val id: String, val name: String, val speaking: Boolean?, val muted: Boolean?, val me: Boolean)
data class Voice(val id: String, val name: String, val server: String, val people: List<Person>)
data class Channel(val id: String, val name: String, val server: String, val people: Int?)
data class Discord(
    val state: String,
    val note: String?,
    val muted: Boolean?,
    val deafened: Boolean?,
    val channel: Voice?,
    val channels: List<Channel>,
)

sealed interface Update {
    data class State(val topic: Topic, val told: Told<Any>) : Update
    data class Failed(val words: String) : Update

    /** In base64, or null if there is no such picture. */
    data class Picture(val name: String, val data: String?) : Update
}

/** Reads one message. Null if it makes no sense: a newer PC may tell things that we do not know. */
fun readUpdate(text: String, now: Long): Update? = runCatching {
    val message = JSONObject(text)
    val topic = Topic.entries.find { message.has(it.word) }
    when {
        topic != null -> Update.State(topic, told(topic, message.get(topic.word), now))
        message.has("failed") -> message.text("failed")?.let(Update::Failed)
        message.has("picture") -> message.optJSONObject("picture")?.let { picture ->
            picture.text("name")?.let { Update.Picture(it, picture.text("data")) }
        }
        else -> null
    }
    // Not only for wrong JSON: values within values within values can use up the stack.
}.getOrNull()

private fun told(topic: Topic, value: Any, now: Long): Told<Any> {
    if (value is JSONArray) return if (topic == Topic.GAMES) Told.Here(games(value)) else Told.Nothing
    if (value !is JSONObject) return Told.Nothing
    if (value.yes("off")) return Told.Off
    return when (topic) {
        Topic.STATS -> Told.Here(stats(value))
        Topic.MEDIA -> Told.Here(media(value, now))
        Topic.VOLUME -> Told.Here(volume(value))
        Topic.KEYS -> Told.Here(
            Shortcuts(
                value.each("keys") { Shortcut(it.text("id") ?: return@each null, it.words("name"), it.words("icon")) },
                value.yes("lock"),
                value.yes("power"),
            ),
        )
        Topic.GAMES -> Told.Nothing
        Topic.AI -> Told.Here(
            Ai(
                value.optJSONObject("claude")?.let(::usage),
                value.optJSONObject("codex")?.let(::usage),
                value.each("sessions") { Session(it.words("name"), it.words("tool"), it.words("state")) },
            ),
        )
        Topic.DISCORD -> Told.Here(discord(value))
    }
}

private fun stats(value: JSONObject): Stats {
    val disk = value.optJSONObject("disk")
    val network = value.optJSONObject("network")
    return Stats(
        value.percent("cpu"),
        value.percent("gpu"),
        value.number("gpu_temp")?.toInt(),
        value.optJSONObject("memory")?.let(::share),
        disk?.percent("busy"),
        disk?.let(::share),
        network?.number("down"),
        network?.number("up"),
    )
}

private fun share(value: JSONObject): Share? {
    val used = value.number("used") ?: return null
    val total = value.number("total") ?: return null
    return if (total > 0 && used >= 0) Share(used, total) else null
}

private fun media(value: JSONObject, now: Long) = Media(
    value.text("player"),
    value.each("players") { Named(it.text("id") ?: return@each null, it.words("name")) },
    value.words("title"),
    value.words("artist"),
    value.yes("playing"),
    value.number("position"),
    value.number("length")?.takeIf { it > 0 },
    value.yes("can_seek"),
    value.yes("can_next"),
    value.yes("can_previous"),
    value.text("picture"),
    now,
)

private fun volume(value: JSONObject) = Volume(
    value.optJSONObject("output")?.let(::level),
    value.each("apps") { AppLevel(it.text("id") ?: return@each null, it.words("name"), level(it) ?: return@each null) },
    value.optJSONObject("microphone")?.flag("muted"),
)

private fun level(value: JSONObject) = value.percent("percent")?.let { Level(it, value.yes("muted")) }

private fun games(list: JSONArray) = list.objects {
    Game(it.text("id") ?: return@objects null, it.words("name"), it.words("store"), it.text("picture"))
}

private fun usage(value: JSONObject) = Usage(
    value.each("limits") { Limit(it.words("name"), it.percent("percent"), it.number("resets")) },
    value.number("read"),
    value.text("note"),
)

private fun discord(value: JSONObject) = Discord(
    value.words("state"),
    value.text("note"),
    value.flag("muted"),
    value.flag("deafened"),
    value.optJSONObject("channel")?.let { channel ->
        Voice(
            channel.words("id"),
            channel.words("name"),
            channel.words("server"),
            channel.each("people") {
                Person(it.words("id"), it.words("name"), it.flag("speaking"), it.flag("muted"), it.yes("me"))
            },
        )
    },
    value.each("channels") {
        Channel(it.text("id") ?: return@each null, it.words("name"), it.words("server"), it.number("people")?.toInt())
    },
)

// JSONObject's own ways turn null into zero or into the word "null".

internal fun JSONObject.text(name: String): String? = opt(name) as? String
internal fun JSONObject.words(name: String): String = text(name) ?: ""
internal fun JSONObject.flag(name: String): Boolean? = opt(name) as? Boolean
internal fun JSONObject.yes(name: String): Boolean = opt(name) == true
internal fun JSONObject.number(name: String): Long? =
    (opt(name) as? Number)?.toDouble()?.takeIf(Double::isFinite)?.let(Math::round)

private fun JSONObject.percent(name: String): Int? = number(name)?.coerceIn(0, 100)?.toInt()

internal inline fun <T> JSONArray.objects(read: (JSONObject) -> T?): List<T> =
    (0 until length()).mapNotNull { i -> optJSONObject(i)?.let(read) }

internal inline fun <T> JSONObject.each(name: String, read: (JSONObject) -> T?): List<T> =
    optJSONArray(name)?.objects(read) ?: emptyList()

/** What the phone may ask of the PC. */
object Ask {
    fun watch(topics: Set<Topic>): String =
        JSONObject().put("watch", JSONArray(topics.sorted().map(Topic::word))).toString()

    fun picture(name: String): String = JSONObject().put("picture", name).toString()

    fun media(action: String) = act("media", action)
    fun seek(position: Long) = act("media", JSONObject().put("seek", position))
    fun player(id: String) = act("media", JSONObject().put("player", id))

    fun output(percent: Int) = volume("output", JSONObject().put("percent", percent))
    fun app(id: String, percent: Int) = volume("app", JSONObject().put("id", id).put("percent", percent))
    fun muteOutput(on: Boolean) = volume("mute_output", on)
    fun muteApp(id: String, on: Boolean) = volume("mute_app", JSONObject().put("id", id).put("on", on))
    fun muteMicrophone(on: Boolean) = volume("mute_microphone", on)

    fun key(id: String) = act("key", id)
    fun power(action: String) = act("power", action)
    fun game(id: String) = act("game", id)

    fun muteMe(on: Boolean) = act("discord", JSONObject().put("mute", on))
    fun deafen(on: Boolean) = act("discord", JSONObject().put("deafen", on))
    fun leave() = act("discord", "leave")
    fun join(id: String) = act("discord", JSONObject().put("join", id))

    private fun volume(what: String, value: Any) = act("volume", JSONObject().put(what, value))
    private fun act(what: String, value: Any): String =
        JSONObject().put("do", JSONObject().put(what, value)).toString()
}

/**
 * Lets through at most one value per [every] milliseconds, and always the last one. A finger on a
 * slider gives a hundred a second. [later] runs something after a time.
 */
class Pace(
    private val every: Long,
    private val now: () -> Long,
    private val later: (Long, () -> Unit) -> Unit,
    private val send: (String) -> Unit,
) {
    private var next = Long.MIN_VALUE
    private var waiting: String? = null

    fun offer(value: String) {
        val time = now()
        when {
            waiting != null -> waiting = value
            time >= next -> {
                next = time + every
                send(value)
            }
            else -> {
                waiting = value
                later(next - time) {
                    val last = waiting
                    waiting = null
                    next = now() + every
                    if (last != null) send(last)
                }
            }
        }
    }
}
