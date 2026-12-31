package app.tether

import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventTimeoutCancellationException
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleStartEffect
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import kotlin.math.min
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/** Lengths of the grid on this screen. */
class Grid(val hold: Hold, width: Dp, height: Dp, text: Float) {
    val gap = 12.dp
    private val between = if (hold == Hold.SIDEWAYS) 20.dp else 10.dp
    val column = (width + between) / hold.columns

    /** On small screens the page scrolls, instead of making everything too small. So it does with large [text]. */
    val row = maxOf((height + gap) / hold.rows, 46.dp * (1 + (text - 1).coerceIn(0f, 1f) * 0.6f))

    fun x(place: Place) = column * place.x
    fun y(place: Place) = row * place.y
    fun width(place: Place) = column * place.w - between
    fun height(place: Place) = row * place.h - gap
    fun height(places: Collection<Place>) = row * (places.maxOfOrNull(Place::bottom) ?: 0)
}

private fun PanelPage.needsPc() = widgets.any { it.kind?.topic != null }

/** Where things are on this screen. [start] and [end] keep clear of its edges and of the camera. */
class Room(val sideways: Boolean, val width: Dp, val height: Dp, val top: Dp, val start: Dp, val end: Dp, val bottom: Dp, text: Float) {
    /** Below the names of the pages. */
    val head = top + 72.dp
    val sheetTop = top + if (sideways) 70.dp else 190.dp
    val sheetStart = if (sideways) start + 280.dp else 0.dp

    /** For pages that lie in the landscape, and for those with a sheet. */
    val open = Grid(if (sideways) Hold.SIDEWAYS else Hold.UPRIGHT, width - start - end, height - head - bottom, text)
    val sheet = Grid(Hold.UPRIGHT, width - sheetStart - 20.dp - end, height - sheetTop - 20.dp - bottom, text)
}

/** The widgets on a stand beside the PC. */
@Composable
fun PanelScreen(pc: Pc) {
    val pager = rememberPagerState { PanelModel.layout.pages.size }
    LifecycleStartEffect(pc) {
        PanelModel.start(pc)
        onStopOrDispose { PanelModel.stop() }
    }
    BackHandler {
        if (PanelModel.editing) PanelModel.editing = false else Model.screen = Screen.Home
    }
    Watching(pager)
    if (PanelModel.link == Link.GONE) Looking(pc)
    val sheet = PanelModel.sheet != null
    // What has to be filled in covers the panel, which only waits meanwhile.
    val waits = if (sheet) Modifier.graphicsLayer { alpha = 0f }.clearAndSetSemantics {} else Modifier
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val sideways = maxWidth > maxHeight
        val safe = WindowInsets.safeDrawing.asPaddingValues()
        val direction = LocalLayoutDirection.current
        val side = if (sideways) 24.dp else 18.dp
        val start = maxOf(side, safe.calculateStartPadding(direction))
        val end = maxOf(side, safe.calculateEndPadding(direction))
        val bottom = maxOf(if (sideways) 14.dp else 20.dp, safe.calculateBottomPadding())
        val top = safe.calculateTopPadding()
        // One and the same as long as the screen is, because a drag must not lose it.
        val text = LocalDensity.current.fontScale
        val (width, height) = maxWidth to maxHeight
        val room = remember(width, height, top, start, end, bottom, text) { Room(sideways, width, height, top, start, end, bottom, text) }
        val density = LocalDensity.current
        var tray by remember { mutableStateOf(0.dp) }
        val editing = PanelModel.editing
        Box(Modifier.fillMaxSize().then(waits)) {
            HorizontalPager(
                pager,
                Modifier.fillMaxSize(),
                userScrollEnabled = !editing,
                key = { PanelModel.layout.pages.getOrNull(it)?.id ?: it },
            ) { index ->
                PanelModel.layout.pages.getOrNull(index)?.let {
                    PageOfWidgets(it, pc, room, index == pager.targetPage && !sheet, if (editing) tray else 0.dp)
                }
            }
            Tabs(pager, room)
            if (editing) {
                val high = Modifier.align(Alignment.BottomCenter).onSizeChanged { tray = with(density) { it.height.toDp() } }
                Tray(pager, high, PaddingValues(start = start, end = end))
            }
            Failure(Modifier.align(Alignment.BottomCenter).padding(bottom = bottom))
        }
        PanelSheets(pager)
    }
}

/** Asks the PC for what is on the screen, and for nothing else. */
@Composable
private fun Watching(pager: PagerState) {
    val topics by remember(pager) {
        derivedStateOf {
            val shown = setOf(pager.currentPage, pager.targetPage)
            val widgets = PanelModel.layout.pages.filterIndexed { i, _ -> i in shown }.flatMap(PanelPage::widgets)
            widgets.mapNotNull { it.kind?.topic }.toSet()
        }
    }
    LaunchedEffect(topics) { PanelModel.watch(topics) }
    if (Topic.STATS in topics && PanelModel.link == Link.CONNECTED) {
        LaunchedEffect(Unit) {
            while (true) {
                delay(1000)
                PanelModel.tick()
            }
        }
    }
}

/** Whether the PC is awake after all decides what the words say. */
@Composable
private fun Looking(pc: Pc) = LaunchedEffect(pc) {
    while (true) {
        if (Model.waking == null) Core.look(pc.id)
        delay(5000)
    }
}

@Composable
private fun Tabs(pager: PagerState, room: Room) {
    val scope = rememberCoroutineScope()
    val shape = RoundedCornerShape(50)
    Column(
        Modifier.fillMaxWidth().padding(start = room.start - 4.dp, top = room.top + 8.dp, end = room.end - 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (room.sideways) IconButton(Icons.BACK, "Back") { Model.screen = Screen.Home }
            val scroll = rememberScrollState()
            Row(
                Modifier
                    .weight(1f, fill = !room.sideways)
                    .background(Look.ground, shape)
                    .clip(shape)
                    .fadeEnds(scroll)
                    .horizontalScroll(scroll)
                    .padding(4.dp),
            ) {
                PanelModel.layout.pages.forEachIndexed { i, page ->
                    val here = i == pager.targetPage
                    val view = remember { BringIntoViewRequester() }
                    var size by remember { mutableStateOf(IntSize.Zero) }
                    // With some of its neighbour, or it would lie in the shade of the edge.
                    val more = with(LocalDensity.current) { 40.dp.toPx() }
                    LaunchedEffect(here, size) {
                        if (here) view.bringIntoView(Rect(-more, 0f, size.width + more, size.height.toFloat()))
                    }
                    Box(
                        Modifier
                            .bringIntoViewRequester(view)
                            .onSizeChanged { size = it }
                            .background(if (here) Look.soft else Color.Transparent, shape)
                            .selectable(here, remember { MutableInteractionSource() }, null, role = Role.Tab) {
                                scope.launch { pager.animateScrollToPage(i) }
                            }
                            .heightIn(min = 46.dp)
                            .padding(horizontal = 14.dp),
                        Alignment.Center,
                    ) { Words(page.name, size = 15.sp, color = if (here) Look.text else Look.quiet, weight = if (here) 600 else 400, lines = 1) }
                }
            }
            IconButton(PanelIcons.GRID, if (PanelModel.editing) "Done arranging" else "Arrange widgets", on = PanelModel.editing) {
                PanelModel.editing = !PanelModel.editing
            }
        }
        if (PanelModel.link == Link.CONNECTING) {
            Words("Connecting", Modifier.padding(top = 6.dp).background(Look.ground, shape).padding(14.dp, 3.dp), size = 14.sp, lines = 1)
        }
    }
}

/** The page as a landscape, or with a headline in it and the widgets on a sheet. */
@Composable
private fun PageOfWidgets(page: PanelPage, pc: Pc, room: Room, here: Boolean, tray: Dp) {
    val link = PanelModel.link
    val editing = PanelModel.editing
    val lost = link != Link.CONNECTED && link != Link.CONNECTING && page.needsPc() && !editing
    val asleep = link == Link.GONE && pc.id !in Model.found && Model.awake[pc.id] != true
    val open = page.open || lost
    val grid = if (open) room.open else room.sheet
    val scroll = rememberScrollState()
    var view by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    var dock by remember { mutableStateOf(0.dp) }
    val foot = if (lost) dock + 12.dp else if (editing) tray else room.bottom

    // Without the PC only those widgets stay that do not need it.
    val shown = page.widgets.filter { it.kind != null && (!lost || it.kind!!.topic == null) }
    var places = Arrange.places(page, grid.hold)
    val sheetHead = if (open || editing) null else headline(page, pc)
    if (sheetHead != null && sheetHead.rows > 0) places = Arrange.lift(places, page.first!!.id, sheetHead.rows)
    val clock = lost && shown.none { it.kind == Kind.CLOCK }
    if (clock) {
        var y = 3
        places = shown.associate { widget ->
            val at = places.getValue(widget.id).let { it.copy(x = 0, y = y, w = maxOf(it.w, 6)) }
            y = at.bottom
            widget.id to at
        }
    }
    val hills = if (open) {
        val stats = shown.find { it.kind == Kind.STATS }?.let { places[it.id] }
        openHills(room, stats, with(density) { scroll.value.toDp() })
    } else if (room.sideways) {
        listOf(0.58f, 0.7f, 0.81f, 0.91f).map { room.height * it }
    } else {
        listOf(142.dp, 166.dp, 190.dp, 210.dp).map { room.top + it }
    }
    if (here) {
        val far = room.height + 60.dp
        Behind(
            when {
                open -> {
                    val line = shown.find { it.kind == Kind.STATS }?.let { places[it.id] }?.let { grid.height(it) / 3 }
                    Scene(
                        if (room.sideways) 0.42f else 0.8f, if (asleep) far else room.height * 0.265f, hills, asleep,
                        load = line != null, rise = if (line == null) 0.dp else (line / 2 - 28.dp).coerceIn(2.dp, 12.dp),
                        // The words stand just below the top of their hill.
                        bent = if (line == null) 1f else (line / 240.dp).coerceIn(0.1f, 0.4f),
                    )
                }
                room.sideways -> Scene(0.33f, if (asleep) far else room.height * 0.51f, hills, asleep, 26.dp)
                else -> Scene(0.9f, if (asleep) far else room.top + 110.dp, hills, asleep, 22.dp)
            },
        )
    }

    /** Words far down are on a dark hill. */
    @Composable
    fun inkAt(place: Place) = if (!open) Look.text else if (room.head + grid.y(place) > hills[2]) Look.onHill else Look.onSky

    Box(Modifier.fillMaxSize()) {
        if (sheetHead != null) Headline(sheetHead, room)
        if (!open && editing) Headline(Top(page.name, "Arranging this page"), room)
        val around = if (open) {
            Modifier.padding(top = room.head - 16.dp).fillMaxSize()
        } else {
            Modifier
                .padding(start = room.sheetStart, top = room.sheetTop)
                .fillMaxSize()
                .background(Look.ground, if (room.sideways) RoundedCornerShape(topStart = 28.dp) else Look.dock)
                .clip(Look.dock)
        }
        Box(
            around
                .onSizeChanged { view = it.height - with(density) { foot.roundToPx() } }
                .verticalScroll(scroll)
                .padding(start = if (open) room.start else 20.dp, end = if (open || room.sideways) room.end else 20.dp, bottom = foot),
        ) {
            if (editing) {
                EditedWidgets(page, grid, scroll, view) { inkAt(it) }
                return@Box
            }
            if (shown.isEmpty() && !lost) {
                return@Box Reason("Nothing is on this page yet. The button at the top right adds something.", Modifier.padding(top = 20.dp))
            }
            Box(Modifier.padding(top = 16.dp).fillMaxWidth().height(grid.height(places.values))) {
                if (clock) {
                    val at = Place(0, 0, 6, 3)
                    Box(Modifier.size(grid.width(at), grid.height(at))) { InInk(Look.onSky) { ClockWidget() } }
                }
                for (widget in shown) {
                    val place = places[widget.id] ?: continue
                    Box(
                        Modifier
                            .offset(grid.x(place), grid.y(place))
                            .size(grid.width(place), grid.height(place))
                            .graphicsLayer { alpha = if (link == Link.CONNECTING && widget.kind?.topic != null) 0.55f else 1f }
                            .holdToArrange(),
                    ) { Placed(widget, open, inkAt(place), sheetHead != null && sheetHead.rows > 0 && widget.id == page.first?.id) }
                }
            }
        }
        if (lost) {
            val measured = Modifier.onSizeChanged { dock = with(density) { it.height.toDp() } }
            if (room.sideways) {
                Box(
                    measured
                        .align(Alignment.BottomEnd)
                        .padding(end = room.end, bottom = room.bottom)
                        .width(350.dp)
                        .background(Look.ground, RoundedCornerShape(28.dp)),
                ) { Away(pc) }
            } else {
                Dock(measured.align(Alignment.BottomCenter)) { Away(pc) }
            }
        }
    }
}

/** Where the hills begin on a page without a sheet: under each reading of the PC, if they are on it. */
private fun openHills(room: Room, stats: Place?, scrolled: Dp): List<Dp> {
    if (stats == null) {
        return (if (room.sideways) listOf(0.59f, 0.72f, 0.85f, 0.98f) else listOf(0.56f, 0.68f, 0.8f, 0.9f)).map { room.height * it }
    }
    val top = room.head + room.open.y(stats) - scrolled
    val line = room.open.height(stats) / 3
    return listOf(top - 2.dp, top + line, top + line * 2, top + line * 3 + 6.dp)
}

/** A widget as it lies on its page: free in the landscape, on a card in it, or on the sheet. */
@Composable
fun Placed(widget: Widget, open: Boolean, ink: Color, lifted: Boolean = false) = when {
    !open -> WidgetOf(widget, lifted)
    widget.kind == Kind.CLOCK || widget.kind == Kind.STATS -> InInk(ink) { WidgetOf(widget, false) }
    else -> BoxWithConstraints(Modifier.fillMaxSize()) {
        // A song in one line needs less than its place.
        val song = widget.kind == Kind.MEDIA
        val small = song && maxHeight < 160.dp && maxWidth > 300.dp
        val size = if (small) Modifier.fillMaxWidth().height(minOf(maxHeight, 86.dp)) else Modifier.fillMaxSize()
        Box(size.background(Look.ground, Look.card).padding(if (song) 12.dp else 16.dp)) { WidgetOf(widget, false) }
    }
}

/** What is most worth knowing of a page. The first widget leaves out as many [rows] that say the same. */
class Top(val title: String, val about: String, val media: Media? = null, val rows: Int = 0)

@Composable
private fun headline(page: PanelPage, pc: Pc): Top {
    val today = SimpleDateFormat(DateFormat.getBestDateTimePattern(Locale.getDefault(), "EEEEdMMMM"), Locale.getDefault()).format(Date(minute()))
    val usual = Top(page.name, if (page.needsPc()) pc.name else today)
    val first = page.first ?: return usual
    val place = first.places.getValue(Hold.UPRIGHT)
    fun rows(kind: Kind, take: Int, leave: Int) = if (first.kind == kind && place.y == 0 && place.w == Hold.UPRIGHT.columns && place.h - take >= leave) take else 0
    return when (first.kind) {
        Kind.MEDIA -> {
            val media = (PanelModel.of<Media>(Topic.MEDIA) as? Told.Here)?.value ?: return usual
            val player = media.players.find { it.id == media.player }?.name ?: ""
            Top(media.title.ifEmpty { player }, listOf(media.artist, player).filter(String::isNotEmpty).joinToString(", "), media, rows(Kind.MEDIA, 2, 3))
        }
        Kind.GAMES -> {
            val games = (PanelModel.of<List<Game>>(Topic.GAMES) as? Told.Here)?.value ?: return usual
            val game = games.find { it.id == PanelModel.game } ?: games.firstOrNull() ?: return usual
            Top(game.name, "From ${game.store}")
        }
        Kind.CLAUDE, Kind.CODEX, Kind.SESSIONS -> {
            val sessions = (PanelModel.of<Ai>(Topic.AI) as? Told.Here)?.value?.sessions ?: return usual
            val waiting = sessions.count { it.state == "waiting" }
            val all = if (sessions.size == 1) "1 session is open" else "${sessions.size} sessions are open"
            when {
                sessions.isEmpty() -> Top(page.name, "No session is running")
                waiting == 0 -> Top("Nobody waits", all)
                else -> Top(if (waiting == 1) "1 waits for you" else "$waiting wait for you", all)
            }
        }
        Kind.VOICE, Kind.VOICE_KEYS -> {
            val channel = (PanelModel.of<Discord>(Topic.DISCORD) as? Told.Here)?.value?.takeIf { it.obstacle() == null }?.channel ?: return usual
            Top(channel.name, channel.about(), rows = rows(Kind.VOICE, 1, 3))
        }
        Kind.WEATHER -> {
            val forecast = forecast(minute()) ?: return usual
            val words = listOf(degrees(forecast.degrees, Weather.fahrenheit), weatherWords(forecast.code).lowercase()).filter(String::isNotEmpty)
            Top(words.joinToString(", "), Weather.city?.name ?: "", rows = rows(Kind.WEATHER, 1, 3))
        }
        else -> usual
    }
}

@Composable
private fun Headline(top: Top, room: Room) = InInk(Look.onSky) {
    @Composable
    fun Texts(modifier: Modifier) = Column(modifier.semantics(mergeDescendants = true) { heading() }) {
        Title(top.title, size = if (top.title.length > 13) 25.sp else 32.sp)
        Words(top.about, Modifier.padding(top = 3.dp), lines = 2)
    }
    if (room.sideways) {
        Column(Modifier.padding(start = room.start + 6.dp, top = room.sheetTop + 14.dp).width(220.dp), Arrangement.spacedBy(12.dp)) {
            if (top.media != null) Album(top.media, 64.dp)
            Texts(Modifier)
        }
    } else {
        Row(
            Modifier.padding(start = room.start + 4.dp, top = room.top + 62.dp, end = 60.dp).height(122.dp),
            Arrangement.spacedBy(14.dp),
            Alignment.CenterVertically,
        ) {
            if (top.media != null) Album(top.media, 76.dp)
            Texts(Modifier.weight(1f))
        }
    }
}

/** Holding a widget anywhere arranges the page. Whatever the finger is on then does nothing. */
private fun Modifier.holdToArrange() = pointerInput(Unit) {
    awaitEachGesture {
        val first = awaitFirstDown(requireUnconsumed = false)
        try {
            withTimeout(650) {
                while (true) {
                    val event = awaitPointerEvent().changes.find { it.id == first.id } ?: break
                    val far = (event.position - first.position).getDistance() > viewConfiguration.touchSlop
                    if (!event.pressed || far) break
                }
            }
        } catch (_: PointerEventTimeoutCancellationException) {
            if (!Held.elsewhere) PanelModel.editing = true
        }
    }
}

/** What to do about a PC that does not answer. */
@Composable
fun Away(pc: Pc, button: Modifier = Modifier) {
    val waking = Model.waking == pc.id
    val awake = pc.id in Model.found || Model.awake[pc.id] == true
    val words = PanelModel.words
    val link = PanelModel.link
    val title = when (link) {
        Link.OLD -> "${pc.name} needs an update"
        Link.OFF -> "The panel of ${pc.name} is off"
        Link.UNPAIRED -> "${pc.name} does not know this ${if (Model.tv) "TV" else "phone"}"
        else -> if (awake) "${pc.name} does not answer" else "${pc.name} is asleep"
    }
    val rest = when {
        waking -> "Waking it. This can take a minute."
        link == Link.GONE && Model.problem != null -> Model.problem!!
        link != Link.GONE && words.isNotEmpty() -> Model.sentence(words)
        link == Link.OLD -> "Update Tether there."
        link == Link.OFF -> "Turn it on in Tether on the PC, on the page Panel. Somebody has to be signed in there."
        link == Link.UNPAIRED -> "Go back and pair it again."
        awake -> "It is awake, but Tether there is not reachable."
        Model.tv -> "Or on another network."
        else -> "Or on another network. Clock, weather, timers and notes still work."
    }
    Column(Modifier.fillMaxWidth().padding(20.dp, 20.dp, 20.dp, 18.dp)) {
        Title(title, Modifier.semantics { heading() }, 25.sp)
        Words(rest, Modifier.padding(top = 4.dp), size = 15.sp, color = Look.quiet)
        val wide = Modifier.padding(top = 14.dp).then(button).fillMaxWidth()
        if (link != Link.GONE) return@Column
        if (waking) Pill("Stop waking", wide, main = true) { Model.stopWaking() } else if (!awake) Pill("Wake it", wide, main = true) { Model.wake(pc) }
    }
}

/** Says briefly that something did not work. */
@Composable
private fun Failure(modifier: Modifier) {
    val words = PanelModel.failed ?: return
    LaunchedEffect(words) {
        delay(5000)
        PanelModel.failed = null
    }
    Box(modifier.padding(horizontal = 24.dp).background(Look.text, Look.card).padding(20.dp, 12.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
        Words(words, size = 15.sp, color = Look.ground, weight = 500)
    }
}

@Composable
fun WidgetOf(widget: Widget, lifted: Boolean) = when (widget.kind) {
    null -> Unit
    Kind.CLOCK -> ClockWidget()
    Kind.WEATHER -> WeatherWidget(lifted)
    Kind.TIMER -> TimerWidget()
    Kind.NOTE -> NoteWidget(widget)
    Kind.MEDIA -> MediaWidget(lifted)
    Kind.STATS -> StatsWidget()
    Kind.VOLUMES -> VolumesWidget()
    Kind.MICROPHONE -> MicrophoneWidget()
    Kind.KEYS -> KeysWidget()
    Kind.POWER -> PowerWidget()
    Kind.GAMES -> GamesWidget()
    Kind.CLAUDE -> UsageWidget("Claude") { it.claude }
    Kind.CODEX -> UsageWidget("Codex") { it.codex }
    Kind.SESSIONS -> SessionsWidget()
    Kind.VOICE -> VoiceWidget(lifted)
    Kind.VOICE_KEYS -> VoiceKeysWidget()
}
