package app.tether

import android.os.SystemClock
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.input.key.type
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale
import kotlin.math.min
import kotlin.math.roundToInt
import kotlinx.coroutines.delay

// The widgets that show and control the PC itself. Those of services are in `Services.kt`.

/** A widget with more in it than there is room for can be scrolled. */
@Composable
fun Scrolling(modifier: Modifier = Modifier, center: Boolean = false, content: @Composable ColumnScope.() -> Unit) = Column(
    modifier.fillMaxSize().verticalScroll(rememberScrollState()),
    horizontalAlignment = if (center) Alignment.CenterHorizontally else Alignment.Start,
    content = content,
)

/** A picture of the PC. Null until it is here. */
@Composable
fun cover(name: String?): ImageBitmap? {
    if (name == null) return null
    LaunchedEffect(name, PanelModel.connection) { PanelModel.covers.want(name) }
    return PanelModel.covers[name]
}

// The readings.

fun gigabytes(bytes: Long) = (bytes / (1L shl 30).toDouble()).roundToInt()

/** Per second, as in 4.2 MB/s. */
fun speed(bytes: Long): String = when {
    bytes < 1000 -> "0 KB/s"
    bytes < 100_000 -> "${bytes / 1000} KB/s"
    bytes < 100_000_000 -> String.format(Locale.ROOT, "%.1f MB/s", bytes / 1e6)
    else -> "${bytes / 1_000_000} MB/s"
}

@Composable
fun StatsWidget() = Shown(PanelModel.of<Stats>(Topic.STATS), "PC readings", "The PC tells no readings.") { stats ->
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth > 520.dp
        // Each line stands on a hill, of which the last is dark.
        Column(Modifier.fillMaxSize()) {
            Line {
                Load("Graphics card", stats.gpu, stats.gpuTemperature?.let { "$it°" }, null)
                Aside("Disk", stats.diskBusy?.let { "$it% busy" }, stats.disk?.let { "${it.percent}% full" }, wide)
            }
            Line {
                Load("Processor", stats.cpu, null, null)
                Aside("Network", stats.down?.let { speed(it) + " down" }, stats.up?.let { speed(it) + " up" }, wide)
            }
            InInk(Look.onHill) {
                Line {
                    Load("Memory", stats.memory?.percent, null, stats.memory?.let { "${gigabytes(it.used)} of ${gigabytes(it.total)} GB" })
                }
            }
        }
    }
}

@Composable
private fun ColumnScope.Line(content: @Composable RowScope.() -> Unit) =
    Row(Modifier.weight(1f).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, content = content)

@Composable
private fun RowScope.Load(name: String, percent: Int?, strong: String?, soft: String?) =
    Row(Modifier.weight(1f).semantics(mergeDescendants = true) {}) {
        if (percent == null && strong == null) return@Row
        if (percent != null) Words("$percent%", Modifier.alignByBaseline().width(64.dp * LocalDensity.current.fontScale.coerceAtLeast(1f)), size = 24.sp, weight = 600, lines = 1)
        Words(name, Modifier.alignByBaseline().weight(1f, fill = false), size = 15.sp, lines = 1)
        if (strong != null) Words(strong, Modifier.alignByBaseline().padding(start = 9.dp), size = 20.sp, weight = 600, lines = 1)
        if (soft != null) Words(soft, Modifier.alignByBaseline().padding(start = 9.dp), size = 14.sp, lines = 1)
    }

@Composable
private fun Aside(name: String, strong: String?, soft: String?, wide: Boolean) {
    if (strong == null && soft == null) return
    val merged = Modifier.semantics(mergeDescendants = true) {}
    if (wide) {
        Row(merged) {
            Words(name, Modifier.alignByBaseline(), size = 15.sp, lines = 1)
            if (strong != null) Words(strong, Modifier.alignByBaseline().padding(start = 12.dp), size = 20.sp, weight = 600, lines = 1)
            if (soft != null) Words(soft, Modifier.alignByBaseline().padding(start = 12.dp), size = 15.sp, lines = 1)
        }
    } else {
        Column(merged, horizontalAlignment = Alignment.End) {
            Words(name, size = 13.sp, lines = 1)
            if (strong != null) Words(strong, size = 13.sp, weight = 600, lines = 1)
            if (soft != null) Words(soft, size = 13.sp, lines = 1)
        }
    }
}

// Sound.

private const val NOTE = "M9 18V6l10-2v12M9 18a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0ZM19 16a2.5 2.5 0 1 1-5 0 2.5 2.5 0 0 1 5 0Z"

@Composable
fun Album(media: Media, size: Dp) {
    val picture = cover(media.picture)
    Box(Modifier.size(size).clip(RoundedCornerShape(16.dp)).background(Look.soft), Alignment.Center) {
        if (picture != null) {
            Image(picture, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        } else {
            Icon(NOTE, size * 0.35f, Look.quiet)
        }
    }
}

@Composable
private fun PlayPause(media: Media, size: Dp) =
    RoundButton(if (media.playing) PanelIcons.PAUSE else PanelIcons.PLAY, if (media.playing) "Pause" else "Play", main = true, size = size) {
        PanelModel.ask(Ask.media("toggle"))
    }

@Composable
private fun Controls(media: Media) = Row(Modifier, Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
    RoundButton(PanelIcons.PREVIOUS, "Previous song", enabled = media.canPrevious) { PanelModel.ask(Ask.media("previous")) }
    PlayPause(media, 64.dp)
    RoundButton(PanelIcons.NEXT, "Next song", enabled = media.canNext) { PanelModel.ask(Ask.media("next")) }
}

/** With its head [lifted] into the landscape only what is pressed is left. */
@Composable
fun MediaWidget(lifted: Boolean) = Shown(PanelModel.of<Media>(Topic.MEDIA), "Sound", "Nothing is playing on the PC.") { media ->
    val player = media.players.find { it.id == media.player }?.name ?: ""
    if (lifted) {
        return@Shown Scrolling(center = true) {
            Position(media)
            Controls(media)
            if (media.players.size > 1) Players(media, player)
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val room = maxHeight
        val width = maxWidth
        if (room < 140.dp && width > 270.dp) {
            Row(Modifier.fillMaxSize(), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
                Album(media, minOf(room, 62.dp))
                Column(Modifier.weight(1f)) {
                    Words(media.title.ifEmpty { player }, weight = 600, lines = 1)
                    if (media.artist.isNotEmpty()) Words(media.artist, size = 14.sp, color = Look.quiet, lines = 1)
                }
                PlayPause(media, 50.dp)
                RoundButton(PanelIcons.NEXT, "Next song", enabled = media.canNext, size = 46.dp) { PanelModel.ask(Ask.media("next")) }
            }
            return@BoxWithConstraints
        }
        if (room < 230.dp) {
            Row(Modifier.fillMaxSize(), Arrangement.spacedBy(20.dp)) {
                val side = minOf(room - 6.dp, width - 212.dp, 150.dp)
                if (side > 60.dp) Album(media, side)
                Column(Modifier.weight(1f)) {
                    Words(media.title.ifEmpty { player }, size = 20.sp, weight = 600, lines = 1)
                    if (media.artist.isNotEmpty() && room > 118.dp) Words(media.artist, size = 15.sp, color = Look.quiet, lines = 1)
                    if (room > 150.dp) Words(player, size = 13.sp, color = Look.quiet, lines = 1)
                    Spacer(Modifier.height(if (room > 165.dp) 14.dp else 6.dp))
                    Controls(media)
                }
            }
            return@BoxWithConstraints
        }
        Scrolling {
            Row(horizontalArrangement = Arrangement.spacedBy(20.dp), verticalAlignment = Alignment.CenterVertically) {
                Album(media, minOf(room - 172.dp, width * 0.4f, 170.dp))
                Column(Modifier.weight(1f)) {
                    Words(media.title.ifEmpty { player }, size = 20.sp, weight = 600, lines = 2)
                    if (media.artist.isNotEmpty()) Words(media.artist, size = 15.sp, color = Look.quiet, lines = 1)
                    Players(media, player)
                }
            }
            Position(media)
            Box(Modifier.fillMaxWidth().padding(bottom = 6.dp), Alignment.Center) { Controls(media) }
        }
    }
}

/** Which program plays. With several, a tap goes on to the next one. */
@Composable
private fun Players(media: Media, name: String) {
    if (media.players.size < 2) return Words(name, size = 13.sp, color = Look.quiet, lines = 1)
    val next = media.players[(media.players.indexOfFirst { it.id == media.player } + 1) % media.players.size]
    Row(
        Modifier
            .heightIn(min = 48.dp)
            .clickable(null, null, role = Role.Button) { PanelModel.ask(Ask.player(next.id)) }
            .semantics { contentDescription = "$name. Change to ${next.name}" },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Words(name, Modifier.weight(1f, fill = false).padding(end = 6.dp), size = 13.sp, color = Look.quiet, lines = 1)
        Icon("M7 9l5-5 5 5M7 15l5 5 5-5", 16.dp, Look.quiet)
    }
}

private fun songTime(milliseconds: Long) = "%d:%02d".format(milliseconds / 60_000, milliseconds / 1000 % 60)

@Composable
private fun Position(media: Media) {
    val length = media.length
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(media) {
        now = SystemClock.elapsedRealtime()
        while (media.playing) {
            delay(1000)
            now = SystemClock.elapsedRealtime()
        }
    }
    val at = media.positionAt(now)
    if (length == null || at == null) return Spacer(Modifier.height(24.dp))
    val say = "${songTime(at)} of ${songTime(length)}"
    Level(
        "Position", at.toFloat(), length.toFloat(), Modifier.fillMaxWidth(), small = true, enabled = media.canSeek, say = say,
        end = { PanelModel.ask(Ask.seek(it.toLong())) },
    )
    Row(Modifier.fillMaxWidth().padding(bottom = 4.dp), Arrangement.SpaceBetween) {
        Words(songTime(at), size = 13.sp, color = Look.quiet)
        Words(songTime(length), size = 13.sp, color = Look.quiet)
    }
}

@Composable
fun VolumesWidget() = Shown(PanelModel.of<Volume>(Topic.VOLUME), "Sound", "The PC has no sound.") { volume ->
    Column(Modifier.fillMaxSize()) {
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            volume.output?.let { output ->
                VolumeLine("", "PC volume", output, { Ask.output(it) }) { Ask.muteOutput(it) }
            }
            for (app in volume.apps) {
                VolumeLine(app.id, app.name, app.level, { Ask.app(app.id, it) }) { Ask.muteApp(app.id, it) }
            }
            if (volume.output == null && volume.apps.isEmpty()) Reason("No program plays anything.")
        }
        volume.microphoneMuted?.let { muted ->
            Pill(
                if (muted) "Microphone is muted" else "Mute microphone",
                Modifier.padding(top = 10.dp, bottom = 4.dp),
                on = muted,
                icon = if (muted) PanelIcons.MIC_OFF else PanelIcons.MIC,
                small = true,
            ) { PanelModel.ask(Ask.muteMicrophone(!muted)) }
        }
    }
}

/** A tap on the name mutes. */
@Composable
private fun VolumeLine(id: String, name: String, level: Level, set: (Int) -> String, mute: (Boolean) -> String) {
    Row(Modifier.fillMaxWidth().height(48.dp), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
        Box(
            Modifier
                .width(100.dp)
                .height(48.dp)
                .clickable(null, null, role = Role.Button) { PanelModel.ask(mute(!level.muted)) }
                .semantics { contentDescription = if (level.muted) "$name is muted. Turn on" else "Mute $name" },
            Alignment.CenterStart,
        ) { Words(name, size = 15.sp, color = if (level.muted) Look.quiet else Look.text, weight = if (id.isEmpty()) 600 else 400, lines = 1) }
        Level(
            name, level.percent.toFloat(), 100f, Modifier.weight(1f),
            say = if (level.muted) "${level.percent} percent, muted" else "${level.percent} percent",
            moving = { PanelModel.askOften(id, set(it.roundToInt())) },
        )
        Words(
            if (level.muted) "Muted" else "${level.percent}",
            Modifier.width(54.dp),
            size = if (level.muted) 13.sp else 15.sp,
            color = Look.quiet,
            align = TextAlign.End,
            lines = 1,
        )
    }
}

@Composable
fun MicrophoneWidget() = Shown(PanelModel.of<Volume>(Topic.VOLUME), "Sound", "The PC has no microphone.") { volume ->
    when (val muted = volume.microphoneMuted) {
        null -> Reason("The PC has no microphone.")
        else -> BigKey(
            if (muted) PanelIcons.MIC_OFF else PanelIcons.MIC,
            if (muted) "Mic is muted" else "Mute mic",
            Modifier.fillMaxSize().padding(bottom = 4.dp),
            on = muted,
        ) { PanelModel.ask(Ask.muteMicrophone(!muted)) }
    }
}

// What the user set up on the PC.

@Composable
fun KeysWidget() = Shown(PanelModel.of<Shortcuts>(Topic.KEYS), "Shortcuts", "There are no shortcuts.") { all ->
    if (all.keys.isEmpty()) {
        Reason("Add shortcuts in Tether on the PC, on the page Panel. They open programs, press keys or type for you.")
        return@Shown
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val columns = ((maxWidth + 10.dp) / (98.dp + 10.dp)).toInt().coerceIn(1, 6)
        Scrolling(Modifier) {
            for (line in all.keys.chunked(columns)) {
                Row(Modifier.fillMaxWidth().padding(bottom = 10.dp), Arrangement.spacedBy(10.dp)) {
                    for (key in line) {
                        BigKey(PanelIcons.ofShortcut(key.icon), key.name, Modifier.weight(1f).height(90.dp)) {
                            PanelModel.ask(Ask.key(key.id))
                        }
                    }
                    repeat(columns - line.size) { Spacer(Modifier.weight(1f)) }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PowerWidget() = Shown(PanelModel.of<Shortcuts>(Topic.KEYS), "Power", "Not possible on this PC.") { all ->
    Scrolling {
        Title("Power", Modifier.padding(bottom = 10.dp), size = 21.sp)
        if (!all.lock && !all.power) {
            Reason("Allow locking or shutting down in Tether on the PC, on the page Panel.")
            return@Scrolling
        }
        FlowRow(Modifier.padding(bottom = 6.dp), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
            if (all.lock) {
                Pill("Lock", small = true) { PanelModel.ask(Ask.power("lock")) }
                Pill("Screen off", small = true) { PanelModel.ask(Ask.power("screen_off")) }
            }
            if (all.power) {
                HoldButton("Hold to sleep") { PanelModel.ask(Ask.power("sleep")) }
                HoldButton("Hold to restart") { PanelModel.ask(Ask.power("restart")) }
                HoldButton("Hold to shut down") { PanelModel.ask(Ask.power("shut_down")) }
            }
        }
    }
}
