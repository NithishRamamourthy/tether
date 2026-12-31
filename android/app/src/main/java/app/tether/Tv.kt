package app.tether

import android.provider.Settings
import android.text.format.DateFormat
import android.view.View
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleStartEffect
import java.util.Date
import kotlin.math.min
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first

/** What is printed on a button of the controller in hand. */
fun nameOf(control: Int, brand: Brand): String {
    val sony = brand == Brand.SONY
    return when (control) {
        PadState.A -> if (sony) "Cross" else "A"
        PadState.B -> if (sony) "Circle" else "B"
        PadState.X -> if (sony) "Square" else "X"
        PadState.Y -> if (sony) "Triangle" else "Y"
        PadState.LB -> if (sony) "L1" else "LB"
        PadState.RB -> if (sony) "R1" else "RB"
        PadState.LT -> if (sony) "L2" else "LT"
        PadState.RT -> if (sony) "R2" else "RT"
        PadState.L3 -> if (sony) "L3" else "Left stick"
        PadState.R3 -> if (sony) "R3" else "Right stick"
        PadState.BACK -> if (sony) "Create" else "View"
        PadState.START -> if (sony) "Options" else "Menu"
        PadState.UP -> "D-pad up"
        PadState.DOWN -> "D-pad down"
        PadState.LEFT -> "D-pad left"
        PadState.RIGHT -> "D-pad right"
        else -> "Nothing"
    }
}

/** A button as it looks on the controller. */
@Composable
fun Glyph(control: Int, brand: Brand) {
    val shape = when (control) {
        PadState.A -> "M7 7l10 10M17 7L7 17"
        PadState.B -> "M12 6a6 6 0 1 0 0 12 6 6 0 0 0 0-12Z"
        PadState.X -> "M7 7h10v10H7Z"
        PadState.Y -> "M12 6l6.5 11h-13Z"
        PadState.UP -> "M12 18V6M7 11l5-5 5 5"
        PadState.DOWN -> "M12 6v12M7 13l5 5 5-5"
        PadState.LEFT -> "M18 12H6M11 7l-5 5 5 5"
        PadState.RIGHT -> "M6 12h12M13 7l5 5-5 5"
        PadState.START -> Icons.MENU.takeIf { brand != Brand.SONY }
        PadState.BACK -> Icons.VIEW.takeIf { brand != Brand.SONY }
        else -> null
    }.takeIf { brand == Brand.SONY || control !in listOf(PadState.A, PadState.B, PadState.X, PadState.Y) }
    val words = when {
        shape != null -> null
        brand == Brand.NONE && control == PadState.A -> "OK"
        brand == Brand.NONE && control == PadState.B -> "Back"
        control == PadState.L3 && brand != Brand.SONY -> "LS"
        control == PadState.R3 && brand != Brand.SONY -> "RS"
        else -> nameOf(control, brand)
    }
    Box(
        Modifier
            .defaultMinSize(24.dp, 24.dp)
            .border(1.5.dp, LocalInk.current ?: Look.quiet, RoundedCornerShape(50))
            .padding(horizontal = if (words != null && words.length > 1) 8.dp else 0.dp),
        Alignment.Center,
    ) {
        if (shape != null) Icon(shape, 16.dp, width = 2.4f) else Words(words!!, size = 12.sp, weight = 600, lines = 1)
    }
}

@Composable
fun Hints(brand: Brand, hints: List<Pair<Int, String>>, modifier: Modifier = Modifier) {
    Row(modifier.height(26.dp), Arrangement.spacedBy(20.dp), Alignment.CenterVertically) {
        for ((control, words) in hints) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Glyph(control, brand)
                Words(words, Modifier.padding(start = 7.dp), size = 14.sp, color = LocalInk.current ?: Look.quiet, lines = 1)
            }
        }
    }
}

/** Gives the ring a place to start. */
@Composable
fun FirstFocus(requester: FocusRequester, vararg keys: Any?) = LaunchedEffect(requester, *keys) {
    // The view needs a moment to take the focus over from the picture.
    repeat(3) {
        withFrameNanos {}
        if (runCatching { requester.requestFocus() }.getOrDefault(false)) return@LaunchedEffect
    }
}

/** The names of the main pages in the middle at the top, and the time. */
@Composable
private fun Tabs(brand: Brand, pages: Boolean) {
    val context = LocalContext.current
    var time by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        while (true) {
            time = DateFormat.getTimeFormat(context).format(Date())
            delay(5000)
        }
    }
    InInk(Look.onSky) {
        Box(Modifier.fillMaxWidth().padding(48.dp, 24.dp).height(52.dp)) {
            if (pages) {
                Row(Modifier.align(Alignment.Center), Arrangement.spacedBy(10.dp), Alignment.CenterVertically) {
                    if (brand != Brand.NONE) Glyph(PadState.LB, brand)
                    Pills(Model.tabs, Model.screen, ground = Look.ground, lit = Look.soft, role = Role.Tab) { Model.screen = it }
                    if (brand != Brand.NONE) Glyph(PadState.RB, brand)
                }
            }
            Words(time, Modifier.align(Alignment.CenterEnd), size = 17.sp)
        }
    }
}

@Composable
fun TvHome(brand: Brand, controllers: Int) {
    val pc = Model.chosen
    val asleep = Model.sleeps(pc)
    val waking = pc != null && Model.waking == pc.id
    val first = remember { FocusRequester() }
    // What the button does that the ring is on. The TV in the picture shows it.
    var shows by remember { mutableStateOf(Shows.GAME) }
    var dock by remember { mutableStateOf(0.dp) }
    val density = LocalDensity.current
    Looking()
    FirstFocus(first, pc, asleep)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        if (dock > 0.dp) {
            val hills = listOf(0.66f, 0.8f, 0.91f, 1.07f).map { (maxHeight - dock) * it }
            Behind(Scene(0.13f, if (asleep) maxHeight + 60.dp else hills[0] - 26.dp, hills, asleep, 38.dp))
        }
        InInk(Look.onSky) {
            Column(Modifier.fillMaxSize().padding(48.dp, 86.dp, 48.dp, dock), horizontalAlignment = Alignment.CenterHorizontally) {
                Title(pc?.name ?: "Your PC, here", size = 38.sp, lines = 1)
                val pads = when (controllers) {
                    0 -> "No controller connected."
                    1 -> "Controller connected."
                    else -> "$controllers controllers connected."
                }
                val words = Model.problem ?: when {
                    pc == null -> "Pair this TV with Tether on your PC once. Then play and use the whole PC from here."
                    waking || asleep -> stateOf(pc)
                    shows == Shows.DESKTOP -> "The whole PC, with the controller as a mouse"
                    shows == Shows.MORE -> "This TV becomes one more screen of the PC"
                    else -> "${stateOf(pc)}. $pads"
                }
                Words(words, Modifier.padding(top = 4.dp).semantics { liveRegion = LiveRegionMode.Polite }, size = 17.sp, align = TextAlign.Center, lines = 2)
                Model.newer?.let { Words("This app is older than Tether $it on your PC, so update it soon.", size = 15.sp, align = TextAlign.Center) }
                BothPictures(
                    pc?.name ?: "A PC", lastPicture(pc), asleep, if (pc == null) Shows.NOTHING else shows,
                    Modifier.weight(1f).padding(top = 10.dp).fillMaxWidth(0.55f),
                )
            }
        }
        Tabs(brand, true)
        Dock(Modifier.align(Alignment.BottomCenter).onSizeChanged { dock = with(density) { it.height.toDp() } }) {
            Row(Modifier.padding(top = 18.dp), Arrangement.spacedBy(12.dp)) {
                val high = Modifier.height(54.dp)
                @Composable
                fun Way(name: String, what: Shows, modifier: Modifier, go: () -> Unit) =
                    Pill(name, modifier.then(high).onFocusChanged { if (it.isFocused) shows = what }, main = shows == what, onClick = go)
                when {
                    pc == null -> Pill("Pair a PC", high.focusRequester(first), main = true) { openPairing() }
                    asleep || waking -> Pill(if (waking) "Stop waking" else "Wake", high.focusRequester(first), main = true) {
                        if (waking) Model.stopWaking() else Model.wake(pc)
                    }
                    else -> {
                        Way("Play here", Shows.GAME, Modifier.focusRequester(first)) { Model.play(pc, true) }
                        Way("Desktop", Shows.DESKTOP, Modifier) { Model.play(pc, true, desktop = true) }
                        Way("Second monitor", Shows.MORE, Modifier) { Model.play(pc, true, desktop = true, second = true) }
                    }
                }
            }
            if (pc != null) Chips(Modifier.horizontalScroll(rememberScrollState()).padding(48.dp, 14.dp, 48.dp, 0.dp), Arrangement.spacedBy(8.dp))
            Row(Modifier.fillMaxWidth().padding(48.dp, 10.dp, 48.dp, 20.dp)) { Hints(brand, listOf(PadState.A to "Choose")) }
        }
    }
}

/** A page whose list is on the right, beside the PC and this TV. */
@Composable
fun TvPage(
    title: String?,
    brand: Brand,
    back: () -> Unit,
    start: FocusRequester?,
    content: @Composable ColumnScope.() -> Unit,
) = TvSheet(title, brand, back, start) { first ->
    Column(
        Modifier
            .weight(1f)
            .focusRequester(first)
            .focusGroup()
            .verticalScroll(rememberScrollState())
            .padding(start = 36.dp, top = 24.dp, end = 48.dp, bottom = 40.dp),
        content = content,
    )
}

/** The same with anything on the sheet. The ring begins at [start], or at what is given to [content]. */
@Composable
private fun TvSheet(title: String?, brand: Brand, back: () -> Unit, start: FocusRequester?, content: @Composable ColumnScope.(FocusRequester) -> Unit) {
    BackHandler(onBack = back)
    val first = remember { FocusRequester() }
    val pc = Model.chosen
    val asleep = Model.sleeps(pc)
    FirstFocus(start ?: first)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        Behind(Scene(0.096f, if (asleep) maxHeight + 60.dp else 212.dp, listOf(250.dp, 300.dp, 356.dp, 430.dp), asleep, 38.dp))
        Tabs(brand, title == null)
        InInk(Look.onSky) {
            Column(Modifier.width(380.dp).padding(start = 48.dp, top = 112.dp, end = 24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                Title(title ?: pc?.name ?: "Your PC, here", size = 28.sp, lines = 2, align = TextAlign.Center)
                if (title == null && pc != null) Words(stateOf(pc), Modifier.padding(top = 4.dp), align = TextAlign.Center)
                BothPictures(pc?.name ?: "A PC", lastPicture(pc), asleep, Shows.NOTHING, Modifier.padding(top = 20.dp).fillMaxWidth().height(110.dp))
            }
        }
        Column(
            Modifier
                .align(Alignment.TopEnd)
                .risen()
                .padding(top = 92.dp)
                .width(maxWidth - 380.dp)
                .fillMaxHeight()
                .background(Look.ground, RoundedCornerShape(topStart = 28.dp)),
        ) {
            content(first)
            // The field that is typed into stays in sight.
            if (Board.open) Spacer(Modifier.height(Board.HEIGHT))
        }
        if (!Board.open) {
            InInk(Look.onHill) {
                Hints(
                    brand,
                    listOf(PadState.A to "Choose", PadState.B to "Back"),
                    Modifier.align(Alignment.BottomStart).padding(start = 48.dp, bottom = 24.dp),
                )
            }
        }
    }
}

/** What Steam has installed on the PC. A press starts a game there and shows it here. */
@Composable
fun SteamPage(brand: Brand) {
    val pc = Model.chosen
    val first = remember { FocusRequester() }
    Looking()
    LifecycleStartEffect(pc) {
        pc?.let(PanelModel::start)
        onStopOrDispose { PanelModel.stop() }
    }
    LaunchedEffect(pc) { PanelModel.watch(setOf(Topic.GAMES)) }
    val told = PanelModel.of<List<Game>>(Topic.GAMES)
    val games = (told as? Told.Here)?.value.orEmpty().filter { it.store == "Steam" }
    val away = PanelModel.link != Link.CONNECTED && PanelModel.link != Link.CONNECTING
    // What can be pressed is another thing then.
    FirstFocus(first, pc, away, games.isEmpty(), Model.waking, Model.sleeps(pc))
    TvSheet(null, brand, { Model.screen = Screen.Home }, first) {
        val inside = Modifier.padding(start = 36.dp, top = 24.dp, end = 48.dp)
        @Composable
        fun Empty(words: String, button: String, press: () -> Unit) = Column(inside, Arrangement.spacedBy(14.dp)) {
            Title("Steam", size = 25.sp)
            Words(words, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
            Pill(button, Modifier.focusRequester(first), onClick = press)
        }
        val home = { Model.screen = Screen.Home }
        when {
            pc == null -> Empty("Pair this TV with Tether on your PC once. Then your Steam games are here.", "Pair a PC") { openPairing() }
            away -> Box(Modifier.padding(start = 16.dp, end = 28.dp)) { Away(pc, Modifier.focusRequester(first)) }
            told == Told.Waiting -> Empty("Looking for your games on ${pc.name}.", "Back to Home", home)
            games.isEmpty() -> Empty("No installed Steam games were found on ${pc.name}.", "Back to Home", home)
            else -> {
                // Back from a game, the ring is on it again.
                val begin = remember { games.indexOfFirst { it.id == PanelModel.game }.coerceAtLeast(0) }
                val start = games.getOrElse(begin) { games.first() }.id
                Title("Steam", inside, 25.sp)
                LazyVerticalGrid(
                    GridCells.Adaptive(100.dp),
                    Modifier.weight(1f).focusGroup(),
                    rememberLazyGridState(begin),
                    PaddingValues(start = 36.dp, top = 14.dp, end = 48.dp, bottom = 40.dp),
                    horizontalArrangement = Arrangement.spacedBy(20.dp),
                    verticalArrangement = Arrangement.spacedBy(18.dp),
                ) {
                    items(games, Game::id) { game ->
                        val source = remember { MutableInteractionSource() }
                        val focused by source.collectIsFocusedAsState()
                        val place = if (game.id == start) Modifier.focusRequester(first) else Modifier
                        GameFace(
                            game,
                            place.ring(focused).clickable(source, null, onClickLabel = "Play on this TV", role = Role.Button) {
                                PanelModel.game = game.id
                                PanelModel.playHere(game)
                            },
                        )
                    }
                }
            }
        }
    }
}

/** A name on the left and what is chosen for it on the right. */
@Composable
private fun Task(control: Int, brand: Brand, task: String, modifier: Modifier, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    Row(
        modifier
            .fillMaxWidth()
            .underline()
            .ring(focused, 14.dp)
            .clickable(source, null, role = Role.Button, onClick = onClick)
            .heightIn(min = 54.dp)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.widthIn(min = 76.dp)) { Glyph(control, brand) }
        Words(nameOf(control, brand), Modifier.weight(1f), weight = 600, lines = 1)
        Words(task, color = Look.quiet, lines = 1)
    }
}

/** What the buttons of a controller do. On phones it is reached from the settings. */
@Composable
fun ControllerPage(brand: Brand, names: List<String>) {
    val choices = Model.choices
    var editing by remember { mutableStateOf<Int?>(null) }
    var last by remember { mutableIntStateOf(PadState.A) }
    var desktop by remember { mutableStateOf(true) }

    // Back to where the list was left.
    val again = remember { FocusRequester() }
    var edited by remember { mutableStateOf(false) }
    val mode = if (desktop) RealPads.DESKTOP else RealPads.GAME
    val shown = if (brand == Brand.NONE) Brand.OTHER else brand
    // Whose buttons the games know.
    val seen = if (shown == Brand.SONY && choices.playstation) Brand.SONY else Brand.OTHER
    // Read here, so that the list is drawn anew when a task changes.
    choices.changes
    val control = editing
    if (control != null) {
        val chosen = remember { FocusRequester() }
        AnyPage(nameOf(control, shown), brand, { editing = null }, chosen) {
            val options = if (desktop) {
                Action.entries.map { it.ordinal to it.label }
            } else {
                PadState.CONTROLS.map { it to nameOf(it, shown) } + (0 to "Nothing")
            }
            val now = if (desktop) RealPads.actionOf(control).ordinal else choices.task(mode, control, control)
            for ((task, words) in options) {
                Line(words, task == now, if (task == now) Modifier.focusRequester(chosen) else Modifier) {
                    choices.give(mode, control, task)
                    editing = null
                }
            }
        }
        return
    }
    AnyPage(if (Model.tv) null else "Controller", brand, { Model.screen = if (Model.tv) Screen.Home else Screen.Settings }, again.takeIf { edited }) {
        Section(if (names.isEmpty()) "No controller connected" else names.joinToString(", "), true)
        Words(if (names.isEmpty()) "Pair one in Android's Bluetooth settings." else "Connected.", Modifier.padding(bottom = 4.dp), size = 15.sp, color = Look.quiet)
        Choice("What the buttons do", listOf(true to "On the desktop", false to "In games"), desktop) { desktop = it }
        if (desktop) {
            Words("Left stick moves the pointer, right stick scrolls. Hold ${nameOf(PadState.START, shown)} for the menu.", Modifier.padding(top = 10.dp), size = 14.sp, color = Look.quiet)
        } else {
            if (shown == Brand.SONY) {
                Choice(
                    "What games see", listOf(true to "PlayStation", false to "Xbox"), choices.playstation,
                    "Choose Xbox for a game that does not react. PlayStation needs Tether 0.4.10 on the PC.",
                ) { choices.playstation = it }
            }
            val what = if (seen == Brand.SONY) "a PlayStation 4 controller" else "an Xbox controller"
            Words("Games see $what. Hold ${nameOf(PadState.START, shown)} for the menu.", Modifier.padding(top = 10.dp), size = 14.sp, color = Look.quiet)
        }
        Column(Modifier.padding(vertical = 8.dp)) {
            for (each in PadState.CONTROLS) {
                val task = if (desktop) RealPads.actionOf(each).label else nameOf(choices.task(mode, each, each), seen)
                Task(each, shown, task, if (each == last) Modifier.focusRequester(again) else Modifier) {
                    last = each
                    edited = true
                    editing = each
                }
            }
        }
        Pill("Put the usual ones back", Modifier.fillMaxWidth()) { choices.usualTasks(mode) }
        Slider("Pointer speed", "${(choices.pointer * 100).toInt()} %", choices.pointer, 0.4f..2.5f) { choices.pointer = it }
        Slider("Dead zone of the sticks", "${(choices.dead * 100).toInt()} %", choices.dead, 0f..0.4f) { choices.dead = it }
        Words("Make it larger if something moves although nobody touches the stick.", Modifier.padding(top = 8.dp), size = 14.sp, color = Look.quiet)
    }
}

@Composable
private fun Line(words: String, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    Box(
        modifier
            .fillMaxWidth()
            .ring(focused, 25.dp)
            .background(if (on) Look.accent else Color.Transparent, RoundedCornerShape(50))
            .selectable(on, source, null, role = Role.RadioButton, onClick = onClick)
            .heightIn(min = 50.dp)
            .padding(18.dp, 4.dp),
        Alignment.CenterStart,
    ) { Words(words, color = if (on) Look.onAccent else Look.text, weight = if (on) 600 else 400) }
}
