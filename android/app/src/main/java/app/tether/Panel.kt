package app.tether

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
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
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
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventTimeoutCancellationException
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.abs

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

/** The widgets on a stand beside the PC. */
@Composable
fun PanelScreen(pc: Pc) {
    val layout = PanelModel.layout
    val pager = rememberPagerState { PanelModel.layout.pages.size }
    LifecycleStartEffect(pc) {
        PanelModel.start(pc)
        onStopOrDispose { PanelModel.stop() }
    }
    BackHandler {
        if (PanelModel.editing) PanelModel.editing = false else Model.screen = Screen.Home
    }
    Watching(pager)
    val away = PanelModel.link == Link.GONE
    if (away) Looking(pc)
    BoxWithConstraints(Modifier.fillMaxSize().background(Look.ground)) {
        val hold = if (maxWidth > maxHeight) Hold.SIDEWAYS else Hold.UPRIGHT
        val live = remember(layout) { layout.pages.map { page -> page.widgets.any { it.kind == Kind.STATS } } }
        val needy = remember(layout) { layout.pages.map(PanelPage::needsPc) }
        // Between two pages it is something between both.
        fun share(of: List<Boolean>): Float {
            val at = pager.currentPage + pager.currentPageOffsetFraction
            return of.indices.sumOf { if (of[it]) maxOf(0.0, 1.0 - abs(at - it)) else 0.0 }.toFloat().coerceIn(0f, 1f)
        }
        Hills(
            PanelModel.history,
            away,
            { share(live) },
            { share(needy) },
            Modifier.fillMaxSize(),
        )
        val safe = WindowInsets.safeDrawing.asPaddingValues()
        val direction = LocalLayoutDirection.current
        val side = if (hold == Hold.SIDEWAYS) 30.dp else 22.dp
        val start = maxOf(side, safe.calculateStartPadding(direction))
        val end = maxOf(side, safe.calculateEndPadding(direction))
        val top = safe.calculateTopPadding()
        val bottom = maxOf(if (hold == Hold.SIDEWAYS) 18.dp else 24.dp, safe.calculateBottomPadding())
        val head = top + if (hold == Hold.SIDEWAYS) 60.dp else 72.dp
        Tabs(pager, Modifier.padding(start = start - 12.dp, end = end - 14.dp, top = top + if (hold == Hold.SIDEWAYS) 6.dp else 10.dp))
        val (width, height) = maxWidth - start - end to maxHeight - head - bottom
        // One and the same as long as the screen is, because a drag must not lose it.
        val text = LocalDensity.current.fontScale
        val grid = remember(hold, width, height, text) { Grid(hold, width, height, text) }
        val density = LocalDensity.current
        var tray by remember { mutableStateOf(0.dp) }
        val editing = PanelModel.editing
        HorizontalPager(
            pager,
            Modifier.fillMaxSize().padding(top = if (editing) head - 14.dp else head, bottom = if (editing) tray else 0.dp),
            userScrollEnabled = !editing,
            key = { PanelModel.layout.pages.getOrNull(it)?.id ?: it },
        ) { index ->
            layout.pages.getOrNull(index)?.let { PageOfWidgets(it, pc, grid, PaddingValues(start, 0.dp, end, bottom)) }
        }
        if (editing) {
            val high = Modifier.align(Alignment.BottomCenter).onSizeChanged { tray = with(density) { it.height.toDp() } }
            Tray(pager, high, PaddingValues(start = start, end = end), bottom)
        }
        Failure(Modifier.align(Alignment.BottomCenter).padding(bottom = bottom))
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
private fun Tabs(pager: PagerState, modifier: Modifier) {
    val scope = rememberCoroutineScope()
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).fadeEnd().horizontalScroll(rememberScrollState()).padding(end = 24.dp)) {
            PanelModel.layout.pages.forEachIndexed { i, page ->
                val here = i == pager.targetPage
                val view = remember { BringIntoViewRequester() }
                var size by remember { mutableStateOf(IntSize.Zero) }
                // With some of its neighbour, or it would lie in the shade of the edge.
                val more = with(LocalDensity.current) { 36.dp.toPx() }
                LaunchedEffect(here, size) {
                    if (here) view.bringIntoView(Rect(-more, 0f, size.width + more, size.height.toFloat()))
                }
                Box(
                    Modifier
                        .bringIntoViewRequester(view)
                        .onSizeChanged { size = it }
                        .selectable(here, remember { MutableInteractionSource() }, null, role = Role.Tab) {
                            scope.launch { pager.animateScrollToPage(i) }
                        }
                        .heightIn(min = 48.dp)
                        .padding(horizontal = 12.dp),
                    Alignment.Center,
                ) { Words(page.name, size = 15.sp, color = if (here) Look.text else Look.quiet, weight = if (here) 600 else 400, lines = 1) }
            }
        }
        if (PanelModel.link == Link.CONNECTING) {
            Words("Connecting", Modifier.padding(horizontal = 8.dp), size = 14.sp, color = Look.quiet, lines = 1)
        }
        IconButton(
            PanelIcons.GRID,
            if (PanelModel.editing) "Done arranging" else "Arrange widgets",
            Modifier.size(48.dp),
            on = PanelModel.editing,
            size = 23.dp,
        ) { PanelModel.editing = !PanelModel.editing }
    }
}

@Composable
private fun PageOfWidgets(page: PanelPage, pc: Pc, grid: Grid, padding: PaddingValues) {
    val link = PanelModel.link
    val away = link != Link.CONNECTED && link != Link.CONNECTING
    val editing = PanelModel.editing
    val needsPc = page.needsPc()
    // Without the PC only those widgets stay that do not need it.
    val shown = page.widgets.filter { it.kind != null && (editing || !away || it.kind!!.topic == null) }
    val places = Arrange.places(page, grid.hold)
    val direction = LocalLayoutDirection.current
    val scroll = rememberScrollState()
    var view by remember { mutableIntStateOf(0) }
    Column(Modifier.fillMaxSize()) {
        Box(
            Modifier.weight(1f).fillMaxWidth().onSizeChanged { view = it.height }.verticalScroll(scroll)
                .padding(start = padding.calculateStartPadding(direction), end = padding.calculateEndPadding(direction)),
        ) {
            if (editing) {
                EditedWidgets(page, pc, grid, scroll, view)
            } else {
                val height = grid.height(shown.mapNotNull { places[it.id] })
                Box(Modifier.fillMaxWidth().height(height)) {
                    for (widget in shown) {
                        val place = places[widget.id] ?: continue
                        Box(
                            Modifier
                                .offset(grid.x(place), grid.y(place))
                                .size(grid.width(place), grid.height(place))
                                .graphicsLayer { alpha = if (link == Link.CONNECTING && widget.kind?.topic != null) 0.55f else 1f }
                                .holdToArrange(),
                        ) { WidgetOf(widget, pc, grid.hold) }
                    }
                }
                if (away && needsPc && shown.none { it.kind == Kind.CLOCK }) {
                    val clock = Place(0, shown.mapNotNull { places[it.id] }.maxOfOrNull(Place::bottom) ?: 0, 6, 3)
                    Box(Modifier.offset(y = grid.y(clock)).size(grid.width(clock), grid.height(clock))) { ClockWidget() }
                }
            }
        }
        if (away && needsPc && !editing) Away(pc, grid.hold, Modifier.padding(padding))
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
private fun Away(pc: Pc, hold: Hold, modifier: Modifier) {
    val waking = Model.waking == pc.id
    val awake = pc.id in Model.found || pc.id in Model.awake
    val words = PanelModel.words
    val link = PanelModel.link
    val title = when (link) {
        Link.OLD -> "${pc.name} needs an update"
        Link.OFF -> "The panel of ${pc.name} is off"
        Link.UNPAIRED -> "${pc.name} does not know this phone"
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
        else -> "Or on another network. Clock, weather, timers and notes still work."
    }
    @Composable
    fun Button(modifier: Modifier) {
        if (link != Link.GONE) return
        if (waking) {
            Pill("Stop waking", modifier) { Model.stopWaking() }
        } else if (!awake) {
            Pill("Wake it", modifier, main = true) { Model.wake(pc) }
        }
    }
    if (hold == Hold.SIDEWAYS) {
        Row(modifier.fillMaxWidth().padding(top = 8.dp), Arrangement.spacedBy(24.dp), Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Big(title, 34.sp)
                Words(rest, Modifier.padding(top = 4.dp), size = 15.sp, color = Look.quiet)
            }
            Button(Modifier)
        }
    } else {
        Column(modifier.fillMaxWidth().padding(top = 8.dp)) {
            Big(title, 34.sp)
            Words(rest, Modifier.padding(top = 4.dp, bottom = 20.dp), size = 15.sp, color = Look.quiet)
            Button(Modifier.fillMaxWidth())
        }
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
    Box(modifier.padding(horizontal = 24.dp).background(Look.text, Look.corner).padding(18.dp, 12.dp).semantics { liveRegion = LiveRegionMode.Polite }) {
        Words(words, size = 15.sp, color = Look.onAccent, weight = 500)
    }
}

@Composable
fun WidgetOf(widget: Widget, pc: Pc, hold: Hold) = when (widget.kind) {
    null -> Unit
    Kind.CLOCK -> ClockWidget()
    Kind.WEATHER -> WeatherWidget()
    Kind.TIMER -> TimerWidget()
    Kind.NOTE -> NoteWidget(widget)
    Kind.MEDIA -> MediaWidget()
    Kind.STATS -> StatsWidget()
    Kind.VOLUMES -> VolumesWidget()
    Kind.MICROPHONE -> MicrophoneWidget()
    Kind.KEYS -> KeysWidget()
    Kind.POWER -> PowerWidget(pc)
    Kind.GAMES -> GamesWidget()
    Kind.CLAUDE -> UsageWidget("Claude") { it.claude }
    Kind.CODEX -> UsageWidget("Codex") { it.codex }
    Kind.SESSIONS -> SessionsWidget()
    Kind.VOICE -> VoiceWidget()
    Kind.VOICE_KEYS -> VoiceKeysWidget()
}
