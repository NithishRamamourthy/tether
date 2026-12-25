package app.tether

import org.json.JSONArray
import org.json.JSONObject

// Which widgets are on which page, and where. Nothing here draws, so all of it can be tested.

/** In cells of the grid. */
data class Place(val x: Int, val y: Int, val w: Int, val h: Int) {
    val bottom get() = y + h

    fun meets(other: Place) =
        x < other.x + other.w && other.x < x + w && y < other.y + other.h && other.y < y + h
}

/** Both ways of holding the phone have their own places. A cell has about the same size in both. */
enum class Hold(val word: String, val columns: Int, val rows: Int) { SIDEWAYS("w", 12, 6), UPRIGHT("u", 6, 14) }

/**
 * The [word] is what is stored, so it must never change. Sizes are the smallest that still work, and
 * those of a new widget.
 */
enum class Kind(
    val word: String,
    val title: String,
    val topic: Topic?,
    val least: Pair<Int, Int>,
    val usual: Pair<Int, Int>,
) {
    CLOCK("clock", "Clock", null, 3 to 2, 6 to 3),
    MEDIA("media", "Now playing", Topic.MEDIA, 4 to 2, 6 to 3),
    STATS("stats", "PC readings", Topic.STATS, 4 to 3, 6 to 5),
    VOLUMES("volumes", "Volumes", Topic.VOLUME, 4 to 3, 6 to 6),
    MICROPHONE("microphone", "Microphone", Topic.VOLUME, 2 to 2, 2 to 2),
    KEYS("keys", "Shortcuts", Topic.KEYS, 2 to 2, 6 to 4),
    POWER("power", "Power", Topic.KEYS, 3 to 2, 6 to 4),
    GAMES("games", "Games", Topic.GAMES, 4 to 5, 6 to 6),
    CLAUDE("claude", "Claude", Topic.AI, 3 to 2, 6 to 4),
    CODEX("codex", "Codex", Topic.AI, 3 to 2, 6 to 4),
    SESSIONS("sessions", "Sessions", Topic.AI, 4 to 2, 6 to 3),
    VOICE("voice", "Discord", Topic.DISCORD, 4 to 3, 6 to 5),
    VOICE_KEYS("voice-keys", "Discord buttons", Topic.DISCORD, 4 to 2, 6 to 5),
    WEATHER("weather", "Weather", null, 3 to 2, 6 to 4),
    TIMER("timer", "Timer", null, 4 to 3, 6 to 4),
    NOTE("note", "Note", null, 2 to 2, 6 to 2),
}

/**
 * [word] is that of its [Kind], or one that only a newer version knows. Such a widget is kept, but
 * neither shown nor in the way.
 */
data class Widget(val id: String, val word: String, val places: Map<Hold, Place> = emptyMap(), val text: String = "") {
    val kind: Kind? get() = Kind.entries.find { it.word == word }
}

data class PanelPage(val id: String, val name: String, val widgets: List<Widget>) {
    /** Lies in the landscape as a whole, because that shows the clock and the readings best. */
    val open get() = widgets.any { it.kind == Kind.CLOCK || it.kind == Kind.STATS }

    /** The one at the top left. */
    val first get() = widgets.filter { it.kind != null && Hold.UPRIGHT in it.places }
        .minWithOrNull(compareBy({ it.places.getValue(Hold.UPRIGHT).y }, { it.places.getValue(Hold.UPRIGHT).x }))
}

data class Layout(val pages: List<PanelPage>) {
    fun page(id: String) = pages.find { it.id == id }

    fun change(id: String, how: (PanelPage) -> PanelPage) = Layout(pages.map { if (it.id == id) how(it) else it })

    /** Not used by any page or widget. */
    fun newId(): String {
        val used = pages.flatMap { page -> page.widgets.map(Widget::id) + page.id }.toSet()
        return generateSequence(1) { it + 1 }.map { "n$it" }.first { it !in used }
    }
}

object Arrange {
    const val MOST_PAGES = 12
    const val MOST_WIDGETS = 24
    const val MOST_ROWS = 60
    const val LONGEST_NAME = 16
    const val LONGEST_NOTE = 2000

    /** Keeps a place on the grid, and large enough for what is in it. */
    fun fit(place: Place, kind: Kind, hold: Hold): Place {
        val w = place.w.coerceIn(minOf(kind.least.first, hold.columns), hold.columns)
        val h = place.h.coerceIn(kind.least.second, hold.rows)
        return Place(place.x.coerceIn(0, hold.columns - w), place.y.coerceIn(0, MOST_ROWS - h), w, h)
    }

    /** The widgets that this version can show, with a place for each. */
    fun places(page: PanelPage, hold: Hold): Map<String, Place> =
        page.widgets.mapNotNull { widget -> widget.places[hold]?.let { widget.id to it } }
            .filter { (id, _) -> page.widgets.first { it.id == id }.kind != null }
            .toMap()

    /** What is left when the first [rows] of the widget [id] are shown somewhere else. */
    fun lift(places: Map<String, Place>, id: String, rows: Int): Map<String, Place> {
        val from = places[id] ?: return places
        return places.mapValues { (each, at) ->
            if (each == id) at.copy(h = at.h - rows) else if (at.y >= from.bottom) at.copy(y = at.y - rows) else at
        }
    }

    /**
     * Puts one widget to a [target] and moves out of the way whatever is there: into the room that has
     * just become free if it fits, or down.
     */
    fun move(page: PanelPage, hold: Hold, id: String, target: Place): PanelPage {
        val kind = page.widgets.find { it.id == id }?.kind ?: return page
        val before = places(page, hold)
        val from = before[id]
        val new = fit(target, kind, hold)
        val done = mutableMapOf(id to new)
        val others = before.filterKeys { it != id }.entries.sortedWith(compareBy({ it.value.y }, { it.value.x }))
        val (inWay, fine) = others.partition { it.value.meets(new) }
        for ((other, place) in fine) done[other] = place
        for ((other, place) in inWay) {
            val swapped = from?.let { place.copy(x = it.x, y = it.y) }
                ?.takeIf { it.x + it.w <= hold.columns && done.values.none(it::meets) }
            done[other] = swapped ?: below(place, done.values)
        }
        return page.at(hold, done)
    }

    /** The next place further down that is free. */
    private fun below(place: Place, taken: Collection<Place>): Place {
        var at = place
        while (true) {
            val wall = taken.filter(at::meets).maxOfOrNull(Place::bottom) ?: return at
            at = at.copy(y = wall)
        }
    }

    /** The first free place, from the top left. */
    private fun free(w: Int, h: Int, hold: Hold, taken: Collection<Place>): Place {
        for (y in 0..MOST_ROWS) {
            for (x in 0..hold.columns - w) {
                val place = Place(x, y, w, h)
                if (taken.none(place::meets)) return place
            }
        }
        return Place(0, taken.maxOfOrNull(Place::bottom) ?: 0, w, h)
    }

    fun add(page: PanelPage, kind: Kind, id: String): PanelPage {
        if (page.widgets.size >= MOST_WIDGETS) return page
        return settle(page.copy(widgets = page.widgets + Widget(id, kind.word)))
    }

    fun remove(page: PanelPage, id: String) = page.copy(widgets = page.widgets.filter { it.id != id })

    /** Gives every widget a place of its own on the grid. What is already right stays as it is. */
    fun settle(page: PanelPage): PanelPage = Hold.entries.fold(page) { now, hold ->
        val done = mutableMapOf<String, Place>()
        val known = now.widgets.filter { it.kind != null }
        val placed = known.filter { hold in it.places }
            .sortedWith(compareBy({ it.places.getValue(hold).y }, { it.places.getValue(hold).x }))
        for (widget in placed) {
            done[widget.id] = below(fit(widget.places.getValue(hold), widget.kind!!, hold), done.values)
        }
        for (widget in known - placed.toSet()) {
            val (w, h) = widget.kind!!.usual
            done[widget.id] = free(minOf(w, hold.columns), minOf(h, hold.rows), hold, done.values)
        }
        now.at(hold, done)
    }

    private fun PanelPage.at(hold: Hold, places: Map<String, Place>) = copy(
        widgets = widgets.map { widget ->
            places[widget.id]?.let { widget.copy(places = widget.places + (hold to it)) } ?: widget
        },
    )

    fun name(text: String) = text.filter { !it.isISOControl() }.trim().take(LONGEST_NAME)

    /** As in `design/panel.html`. */
    fun usual(): Layout {
        fun widget(kind: Kind, id: String, sideways: Place, upright: Place) =
            Widget(id, kind.word, mapOf(Hold.SIDEWAYS to sideways, Hold.UPRIGHT to upright))
        return Layout(
            listOf(
                PanelPage(
                    "desk", "Desk",
                    listOf(
                        widget(Kind.CLOCK, "desk-clock", Place(0, 0, 6, 3), Place(0, 0, 6, 3)),
                        widget(Kind.MEDIA, "desk-media", Place(6, 0, 6, 3), Place(0, 4, 6, 3)),
                        widget(Kind.STATS, "desk-stats", Place(0, 3, 12, 3), Place(0, 9, 6, 5)),
                    ),
                ),
                PanelPage(
                    "sound", "Sound",
                    listOf(
                        widget(Kind.MEDIA, "sound-media", Place(0, 0, 5, 6), Place(0, 0, 6, 6)),
                        widget(Kind.VOLUMES, "sound-volumes", Place(5, 0, 7, 6), Place(0, 6, 6, 7)),
                    ),
                ),
                PanelPage(
                    "keys", "Keys",
                    listOf(
                        widget(Kind.KEYS, "keys-keys", Place(0, 0, 12, 4), Place(0, 0, 6, 5)),
                        widget(Kind.POWER, "keys-power", Place(0, 4, 12, 2), Place(0, 5, 6, 5)),
                    ),
                ),
                PanelPage(
                    "games", "Games",
                    listOf(widget(Kind.GAMES, "games-games", Place(0, 0, 12, 6), Place(0, 0, 6, 14))),
                ),
                PanelPage(
                    "claude", "Claude",
                    listOf(
                        widget(Kind.CLAUDE, "claude-claude", Place(0, 0, 6, 4), Place(0, 0, 6, 4)),
                        widget(Kind.CODEX, "claude-codex", Place(6, 0, 6, 4), Place(0, 4, 6, 4)),
                        widget(Kind.SESSIONS, "claude-sessions", Place(0, 4, 12, 2), Place(0, 8, 6, 6)),
                    ),
                ),
                PanelPage(
                    "discord", "Discord",
                    listOf(
                        widget(Kind.VOICE, "discord-voice", Place(0, 0, 6, 6), Place(0, 0, 6, 5)),
                        widget(Kind.VOICE_KEYS, "discord-keys", Place(6, 0, 6, 6), Place(0, 5, 6, 6)),
                    ),
                ),
                PanelPage(
                    "day", "Day",
                    listOf(
                        widget(Kind.WEATHER, "day-weather", Place(0, 0, 6, 4), Place(0, 0, 6, 4)),
                        widget(Kind.TIMER, "day-timer", Place(6, 0, 6, 4), Place(0, 4, 6, 4)),
                        widget(Kind.NOTE, "day-note", Place(0, 4, 12, 2), Place(0, 8, 6, 4)),
                    ),
                ),
            ),
        )
    }

    fun save(layout: Layout): String = JSONObject().put("version", 1).put(
        "pages",
        JSONArray(
            layout.pages.map { page ->
                JSONObject().put("id", page.id).put("name", page.name).put(
                    "widgets",
                    JSONArray(
                        page.widgets.map { widget ->
                            val json = JSONObject().put("id", widget.id).put("kind", widget.word)
                            if (widget.text.isNotEmpty()) json.put("text", widget.text)
                            for ((hold, at) in widget.places) {
                                json.put(hold.word, JSONArray(listOf(at.x, at.y, at.w, at.h)))
                            }
                            json
                        },
                    ),
                )
            },
        ),
    ).toString()

    /** Takes whatever makes sense of a file. Null if that is nothing. */
    fun load(text: String): Layout? = runCatching {
        val used = mutableSetOf<String>()
        val pages = JSONObject(text).each("pages") { page ->
            val id = page.text("id")?.takeIf(used::add) ?: return@each null
            val widgets = page.each("widgets") { widget ->
                val own = widget.text("id")?.takeIf(used::add) ?: return@each null
                val word = widget.text("kind") ?: return@each null
                val places = Hold.entries.mapNotNull { hold -> place(widget.optJSONArray(hold.word))?.let { hold to it } }
                Widget(own, word, places.toMap(), widget.words("text").take(LONGEST_NOTE))
            }
            settle(PanelPage(id, name(page.words("name")).ifEmpty { "Page" }, widgets.take(MOST_WIDGETS)))
        }
        Layout(pages.take(MOST_PAGES)).takeIf { it.pages.isNotEmpty() }
    }.getOrNull()

    private fun place(numbers: JSONArray?): Place? {
        if (numbers == null || numbers.length() != 4) return null
        val (x, y, w, h) = (0..3).map { (numbers.opt(it) as? Number)?.toInt() ?: return null }
        // So large that sums would run over.
        if (listOf(x, y, w, h).any { it !in -1000..1000 }) return null
        return Place(x, y, w, h)
    }
}
