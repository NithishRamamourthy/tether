package app.tether

import android.text.format.DateFormat
import android.text.format.DateUtils
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.min
import kotlinx.coroutines.flow.first

// The widgets for games, Claude, Codex and Discord on the PC.

/** Some colour that stays the same for a name. */
private fun <T> List<T>.of(name: String) = this[Math.floorMod(name.hashCode(), size)]

// Games.

private val grounds = listOf(0xff17384a, 0xff6d2230, 0xff1f4a3a, 0xff2b2560, 0xff7a4a1c, 0xff24464f).map(::Color)

@Composable
fun GamesWidget() = Shown(PanelModel.of<List<Game>>(Topic.GAMES), "Games", "No games were found on the PC.") { games ->
    if (games.isEmpty()) return@Shown Reason("No games from Steam or Epic were found on the PC.")
    val game = games.find { it.id == PanelModel.game } ?: games.first()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val room = maxHeight
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(bottom = 10.dp), Arrangement.spacedBy(10.dp)) {
                Pill("Play here", Modifier.weight(1f).height(50.dp), main = true) { PanelModel.playHere(game) }
                Pill("Start on the PC", Modifier.weight(1f).height(50.dp), small = true) { PanelModel.ask(Ask.game(game.id)) }
            }
            if (room < 420.dp) {
                // What is left after the names and the buttons.
                val width = ((room - 118.dp) / 1.5f).coerceIn(64.dp, 150.dp)
                LazyRow(
                    Modifier.weight(1f).fillMaxWidth(),
                    contentPadding = PaddingValues(6.dp, 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(18.dp),
                ) {
                    items(games, Game::id) { GameTile(it, it == game, Modifier.width(width)) { PanelModel.game = it.id } }
                }
            } else {
                LazyVerticalGrid(
                    GridCells.Adaptive(96.dp),
                    Modifier.weight(1f, fill = false).fillMaxWidth(),
                    contentPadding = PaddingValues(6.dp),
                    horizontalArrangement = Arrangement.spacedBy(16.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    items(games, Game::id) { GameTile(it, it == game, Modifier) { PanelModel.game = it.id } }
                }
            }
        }
    }
}

@Composable
private fun GameTile(game: Game, chosen: Boolean, modifier: Modifier, choose: () -> Unit) =
    GameFace(game, modifier.selectable(chosen, remember { MutableInteractionSource() }, null, role = Role.RadioButton, onClick = choose), chosen, game.store)

/** The picture and name of a game, and [about] it. */
@Composable
fun GameFace(game: Game, modifier: Modifier, chosen: Boolean = false, about: String? = null) {
    val picture = cover(game.picture)
    val shape = RoundedCornerShape(16.dp)
    Column(modifier) {
        Box(
            Modifier
                .fillMaxWidth()
                .aspectRatio(2 / 3f)
                .drawBehind {
                    if (!chosen) return@drawBehind
                    val gap = 4.dp.toPx()
                    drawRoundRect(
                        Look.accent,
                        Offset(-gap, -gap),
                        Size(size.width + 2 * gap, size.height + 2 * gap),
                        CornerRadius(20.dp.toPx()),
                        style = Stroke(3.dp.toPx()),
                    )
                }
                .background(grounds.of(game.name), shape)
                .clip(shape),
            Alignment.Center,
        ) {
            if (picture != null) {
                Image(picture, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            } else {
                Title(game.name.take(1).uppercase(), Modifier.clearAndSetSemantics {}, 44.sp, 1, color = Look.onHill)
            }
        }
        Words(game.name, Modifier.padding(top = 7.dp), size = 15.sp, weight = if (chosen) 600 else 400, lines = 1)
        if (about != null) Words(about, size = 13.sp, color = Look.quiet, lines = 1)
    }
}

// Claude and Codex.

/** The time if that is soon, or else the day. */
@Composable
private fun resetWords(seconds: Long, now: Long): String {
    val context = LocalContext.current
    val at = seconds * 1000
    val time = DateFormat.getTimeFormat(context).format(Date(at))
    return when {
        at <= now -> "Was reset at $time"
        at - now < 20 * 3600_000L -> "Resets at $time"
        at - now < 7 * 24 * 3600_000L -> "Resets on " + SimpleDateFormat("EEEE", Locale.getDefault()).format(Date(at))
        else -> "Resets on " + SimpleDateFormat(DateFormat.getBestDateTimePattern(Locale.getDefault(), "dMMMM"), Locale.getDefault()).format(Date(at))
    }
}

/** How long ago something was, in words. */
fun ageWords(then: Long, now: Long): String = when (val minutes = maxOf(0, now - then) / 60_000) {
    0L -> "just now"
    1L -> "1 minute ago"
    in 2..59 -> "$minutes minutes ago"
    in 60..119 -> "1 hour ago"
    in 120..24 * 60 - 1 -> "${minutes / 60} hours ago"
    else -> DateUtils.getRelativeTimeSpanString(then, now, DateUtils.DAY_IN_MILLIS).toString()
}

@Composable
fun UsageWidget(name: String, of: (Ai) -> Usage?) {
    Shown(PanelModel.of<Ai>(Topic.AI), "Claude and Codex", "There is nothing to show.") { ai ->
        val usage = of(ai)
        val now = minute()
        Scrolling {
            Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween, Alignment.CenterVertically) {
                Title(name, size = 21.sp)
                if (usage?.read != null && usage.limits.isNotEmpty()) {
                    Words("Read " + ageWords(usage.read * 1000, now), size = 13.sp, color = Look.quiet)
                }
            }
            if (usage == null) {
                Reason("$name is not on the PC.", Modifier.padding(top = 6.dp))
                return@Scrolling
            }
            for (limit in usage.limits) {
                Column(Modifier.padding(top = 9.dp).semantics(mergeDescendants = true) {}) {
                    Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
                        Words(limit.name, Modifier.weight(1f), size = 15.sp, lines = 1)
                        if (limit.percent != null) Words("${limit.percent}% used", size = 15.sp, weight = 600, lines = 1)
                    }
                    if (limit.percent != null) Meter(limit.percent, Modifier.padding(top = 5.dp, bottom = 4.dp))
                    if (limit.resets != null) Words(resetWords(limit.resets, now), size = 13.sp, color = Look.quiet)
                }
            }
            if (usage.note != null) Reason(usage.note, Modifier.padding(top = 8.dp))
        }
    }
}

@Composable
fun SessionsWidget() = Shown(PanelModel.of<Ai>(Topic.AI), "Claude and Codex", "There is nothing to show.") { ai ->
    if (ai.sessions.isEmpty()) return@Shown Reason("No session is running.")
    val order = listOf("waiting", "working")
    Scrolling {
        ai.sessions.sortedBy { session -> order.indexOf(session.state).let { if (it < 0) 9 else it } }.forEachIndexed { i, session ->
            if (i > 0) Box(Modifier.fillMaxWidth().height(1.dp).background(Look.line))
            val waits = session.state == "waiting"
            val (icon, words) = when (session.state) {
                "waiting" -> PanelIcons.WAIT to "Waiting for you"
                "working" -> PanelIcons.BUSY to "Working"
                "done" -> PanelIcons.DONE to "Finished"
                // Unknown, or from a newer PC.
                else -> "M6 12h.01M12 12h.01M18 12h.01" to session.state
            }
            Row(
                Modifier.fillMaxWidth().heightIn(min = 47.dp).semantics(mergeDescendants = true) {},
                Arrangement.spacedBy(12.dp),
                Alignment.CenterVertically,
            ) {
                // The panel can stay open for hours.
                if (session.state == "working") Busy(22.dp, Look.quiet, 1.8f, calm = true)
                else Icon(icon, 22.dp, if (waits) Look.accent else Look.quiet, 1.8f)
                Row(Modifier.weight(1f), Arrangement.spacedBy(8.dp)) {
                    Words(session.name, Modifier.weight(1f, fill = false), size = 15.sp, lines = 1)
                    Words(session.tool, size = 15.sp, color = Look.quiet, lines = 1)
                }
                if (words.isNotEmpty()) Words(words, size = 15.sp, color = if (waits) Look.text else Look.quiet, weight = if (waits) 600 else 400, lines = 1)
            }
        }
    }
}

// Discord.

private val faces = listOf(0xffffc27a, 0xff9fd3c7, 0xffc9b6f2, 0xffffb199, 0xffa9c8f0, 0xffe6d38a).map(::Color)
private val speaking = Color(0xff6fbf86)

/** Why there is nothing to show of Discord, or null if there is. */
fun Discord.obstacle() = when (state) {
    "ready" -> null
    "setup" -> note ?: "Set up Discord in Tether on the PC, on the page Panel."
    "closed" -> note ?: "Discord is not open on the PC."
    "asking" -> note ?: "Discord on the PC asks whether Tether may connect. Allow it there."
    else -> note ?: "Discord does not answer."
}

fun Voice.about() = listOf(server, people(people.size)).filter(String::isNotEmpty).joinToString(", ")

private fun people(count: Int) = if (count == 1) "1 person" else "$count people"

@Composable
fun VoiceWidget(lifted: Boolean) = Shown(PanelModel.of<Discord>(Topic.DISCORD), "Discord", "There is nothing to show.") { discord ->
    val obstacle = discord.obstacle()
    Scrolling {
        val channel = discord.channel
        if (obstacle != null || channel == null) {
            Big("Discord", 34.sp)
            Reason(obstacle ?: "You are in no voice channel.", Modifier.padding(top = 4.dp))
            return@Scrolling
        }
        if (!lifted) {
            Big(channel.name, 34.sp)
            Words(channel.about(), Modifier.padding(top = 2.dp, bottom = 12.dp), size = 15.sp, color = Look.quiet, lines = 1)
        }
        for (line in channel.people.chunked(2)) {
            Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), Arrangement.spacedBy(6.dp)) {
                for (person in line) Face(person, discord, Modifier.weight(1f))
                if (line.size == 1) Spacer(Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun Face(person: Person, discord: Discord, modifier: Modifier) {
    val muted = if (person.me) discord.muted ?: person.muted else person.muted
    val words = when {
        muted == true -> "Muted"
        person.speaking == true -> "Speaking"
        muted == null || person.speaking == null -> ""
        else -> "Listening"
    }
    Row(
        modifier.heightIn(min = 62.dp).padding(start = 5.dp).semantics(mergeDescendants = true) {},
        Arrangement.spacedBy(14.dp),
        Alignment.CenterVertically,
    ) {
        val ring = if (words == "Speaking") Modifier.border(3.dp, speaking, CircleShape) else Modifier
        Box(ring.size(52.dp).padding(if (words == "Speaking") 5.dp else 0.dp).background(faces.of(person.name), CircleShape), Alignment.Center) {
            Words(person.name.take(1).uppercase(), Modifier.clearAndSetSemantics {}, size = 19.sp, color = Color(0xff2a1420), weight = 600)
        }
        Column {
            Words(if (person.me) "You" else person.name, size = 15.sp, weight = 600, lines = 1)
            if (words.isNotEmpty()) Words(words, size = 13.sp, color = Look.quiet, lines = 1)
        }
    }
}

@Composable
fun VoiceKeysWidget() = Shown(PanelModel.of<Discord>(Topic.DISCORD), "Discord", "There is nothing to show.") { discord ->
    // The other widget says why, if it is there.
    if (discord.obstacle() != null) {
        val both = PanelModel.layout.pages.any { page -> page.widgets.any { it.kind == Kind.VOICE } && page.widgets.any { it.kind == Kind.VOICE_KEYS } }
        if (!both) Reason(discord.obstacle()!!)
        return@Shown
    }
    Scrolling {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
            val key = Modifier.weight(1f).height(90.dp)
            BigKey(if (discord.muted == true) PanelIcons.MIC_OFF else PanelIcons.MIC, if (discord.muted == true) "Muted" else "Mute", key, on = discord.muted) {
                PanelModel.ask(Ask.muteMe(discord.muted != true))
            }
            BigKey(if (discord.deafened == true) PanelIcons.EAR_OFF else PanelIcons.EAR, if (discord.deafened == true) "Deafened" else "Deafen", key, on = discord.deafened) {
                PanelModel.ask(Ask.deafen(discord.deafened != true))
            }
            BigKey(PanelIcons.LEAVE, "Leave", key, enabled = discord.channel != null) { PanelModel.ask(Ask.leave()) }
        }
        // Such as that Discord unmutes when the panel closes.
        if (discord.note != null) Reason(discord.note, Modifier.padding(top = 12.dp))
        val others = discord.channels.filter { it.id != discord.channel?.id }
        if (others.isEmpty()) return@Scrolling
        Title(if (discord.channel == null) "Channels" else "Other channels", Modifier.padding(top = 20.dp, bottom = 2.dp), size = 21.sp)
        for (channel in others) {
            Row(Modifier.fillMaxWidth().heightIn(min = 60.dp), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
                Row(Modifier.weight(1f), Arrangement.spacedBy(8.dp)) {
                    Words(channel.name, Modifier.weight(1f, fill = false), size = 15.sp, lines = 1)
                    Words(channel.people?.let(::people) ?: channel.server, size = 15.sp, color = Look.quiet, lines = 1)
                }
                Pill("Join", small = true) { PanelModel.ask(Ask.join(channel.id)) }
            }
        }
    }
}
