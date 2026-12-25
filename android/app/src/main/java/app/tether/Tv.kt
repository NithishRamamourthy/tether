package app.tether

import android.text.format.DateFormat
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Date
import kotlinx.coroutines.delay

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
            .border(1.5.dp, Look.quiet, RoundedCornerShape(50))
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
                Words(words, Modifier.padding(start = 7.dp), size = 13.sp, color = Look.quiet, lines = 1)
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

@Composable
private fun Tabs(modifier: Modifier) {
    val context = LocalContext.current
    var time by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        while (true) {
            time = DateFormat.getTimeFormat(context).format(Date())
            delay(5000)
        }
    }
    Row(modifier.fillMaxWidth(), Arrangement.spacedBy(8.dp), Alignment.CenterVertically) {
        for ((screen, name) in Model.tabs) {
            val source = remember { MutableInteractionSource() }
            val focused by source.collectIsFocusedAsState()
            val on = Model.screen == screen
            Box(
                Modifier
                    .ring(focused, RoundedCornerShape(50))
                    .clickable(source, null, role = Role.Tab) { Model.screen = screen }
                    .semantics { if (on) contentDescription = "$name, shown" }
                    .padding(14.dp, 7.dp),
            ) { Words(name, size = 16.sp, color = if (on) Look.text else Look.quiet, weight = if (on) 600 else 400) }
        }
        Spacer(Modifier.weight(1f))
        Words(time, size = 16.sp)
    }
}

private val shade = Brush.horizontalGradient(
    0f to Color(0xd91e0e22), 0.5f to Color(0x661e0e22), 0.8f to Color(0x001e0e22),
)

@Composable
fun TvHome(brand: Brand, controllers: Int) {
    val pc = Model.chosen
    val picture = lastPicture(pc)
    val first = remember { FocusRequester() }
    LaunchedEffect(pc) {
        while (pc != null) {
            if (Model.waking == null) Core.look(pc.id)
            delay(5000)
        }
    }
    FirstFocus(first, pc)
    BoxWithConstraints(Modifier.fillMaxSize()) {
        Wallpaper(Modifier.fillMaxSize(), shade = 0.4f)
        Box(Modifier.fillMaxSize().background(shade))
        Framed(
            picture,
            Modifier
                .align(Alignment.TopStart)
                .padding(start = maxWidth * 0.54f, top = maxHeight * 0.19f)
                // Wider than there is room, so that it runs off the edge.
                .wrapContentWidth(Alignment.Start, unbounded = true)
                .size(maxWidth * 0.55f, maxWidth * 0.31f),
        )
        Tabs(Modifier.padding(36.dp, 20.dp, 48.dp, 0.dp))
        Column(
            Modifier.align(Alignment.CenterStart).padding(start = 50.dp).widthIn(max = maxWidth * 0.46f),
            Arrangement.spacedBy(14.dp),
        ) {
            Title(pc?.name ?: "Your PC, here", size = 58.sp)
            val waking = pc != null && Model.waking == pc.id
            val awake = pc != null && (pc.id in Model.found || pc.id in Model.awake)
            val state = when {
                pc == null -> "Pair this TV with Tether on your PC once. Then play and use the whole PC from here."
                waking -> "Waking it. This can take a minute."
                awake -> "Awake."
                else -> "Asleep, or on another network."
            }
            val pads = when (controllers) {
                0 -> "No controller connected."
                1 -> "Controller connected."
                else -> "$controllers controllers connected."
            }
            Words(Model.problem ?: if (pc == null || waking) state else "$state $pads", Modifier.padding(bottom = 6.dp), size = 18.sp, color = Look.quiet)
            if (pc == null) {
                Raised("Pair a PC", Modifier.focusRequester(first), main = true) { openPairing() }
            } else {
                Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                    Raised("Play here", Modifier.focusRequester(first), main = true) { Model.play(pc, true) }
                    Raised("Desktop") { Model.play(pc, true, desktop = true) }
                    Raised("Second monitor") { Model.play(pc, true, desktop = true, second = true) }
                }
                Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                    if (waking) Raised("Stop waking") { Model.stopWaking() } else if (!awake) Raised("Wake") { Model.wake(pc) }
                    val others = Model.devices
                    if (others.size > 1) {
                        Raised("Another PC") {
                            Model.choices.last = others[(others.indexOf(pc) + 1) % others.size].id
                            Model.problem = null
                        }
                    }
                    Raised("Pair a PC") { openPairing() }
                }
            }
        }
        Hints(
            brand,
            listOf(PadState.A to "Choose") + if (brand == Brand.NONE) emptyList() else listOf(PadState.RB to "Next page"),
            Modifier.align(Alignment.BottomStart).padding(start = 50.dp, bottom = 24.dp),
        )
    }
}

/** A page with a list on the left. */
@Composable
fun TvPage(title: String?, brand: Brand, back: () -> Unit, start: FocusRequester?, content: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = back)
    val first = remember { FocusRequester() }
    FirstFocus(start ?: first)
    Box(Modifier.fillMaxSize()) {
        Wallpaper(Modifier.fillMaxSize(), shade = 0.8f)
        Column(Modifier.fillMaxSize()) {
            if (title == null) {
                Tabs(Modifier.padding(36.dp, 20.dp, 48.dp, 8.dp))
            } else {
                Title(title, Modifier.padding(50.dp, 30.dp, 50.dp, 10.dp), size = 34.sp, lines = 1)
            }
            Column(
                Modifier
                    .weight(1f)
                    .focusRequester(first)
                    .focusGroup()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 50.dp, vertical = 6.dp)
                    .widthIn(max = 600.dp),
                content = content,
            )
            if (Board.open) {
                // The field that is typed into stays in sight.
                Spacer(Modifier.height(Board.HEIGHT))
                return@Column
            }
            val hints = listOf(PadState.A to "Choose", PadState.B to "Back")
            Hints(
                brand,
                if (title != null || brand == Brand.NONE) hints else hints + (PadState.RB to "Next page"),
                Modifier.padding(start = 50.dp, top = 8.dp, bottom = 24.dp),
            )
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
            .ring(focused)
            .clickable(source, null, role = Role.Button, onClick = onClick)
            .padding(12.dp, 9.dp),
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
    // Read here, so that the list is drawn anew when a task changes.
    choices.changes
    val control = editing
    if (control != null) {
        val chosen = remember { FocusRequester() }
        AnyPage("${nameOf(control, shown)} button", brand, { editing = null }, chosen) {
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
            Spacer(Modifier.height(30.dp))
        }
        return
    }
    AnyPage(if (Model.tv) null else "Controller", brand, { Model.screen = if (Model.tv) Screen.Home else Screen.Settings }, again.takeIf { edited }) {
        Words(
            if (names.isEmpty()) "No controller connected. Pair one in Android's Bluetooth settings." else names.joinToString(", "),
            Modifier.padding(bottom = 4.dp), color = Look.quiet,
        )
        Choice("What the buttons do", listOf(true to "On the desktop", false to "In games"), desktop) { desktop = it }
        if (desktop) {
            Words("Left stick moves the pointer, right stick scrolls. Hold ${nameOf(PadState.START, shown)} for the menu.", size = 14.sp, color = Look.quiet)
        } else {
            Words("Games see an Xbox controller. Hold ${nameOf(PadState.START, shown)} for the menu.", size = 14.sp, color = Look.quiet)
        }
        Column(Modifier.padding(vertical = 8.dp)) {
            for (each in PadState.CONTROLS) {
                val task = if (desktop) RealPads.actionOf(each).label else nameOf(choices.task(mode, each, each), Brand.OTHER)
                Task(each, shown, task, if (each == last) Modifier.focusRequester(again) else Modifier) {
                    last = each
                    edited = true
                    editing = each
                }
            }
        }
        Raised("Put the usual ones back", Modifier.fillMaxWidth()) { choices.usualTasks(mode) }
        Slider("Pointer speed", "${(choices.pointer * 100).toInt()} %", choices.pointer, 0.4f..2.5f) { choices.pointer = it }
        Slider("Dead zone of the sticks", "${(choices.dead * 100).toInt()} %", choices.dead, 0f..0.4f) { choices.dead = it }
        Words("Make it larger if something moves although nobody touches the stick.", size = 14.sp, color = Look.quiet)
        Spacer(Modifier.height(30.dp))
    }
}

@Composable
private fun Line(words: String, on: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    Box(
        modifier
            .fillMaxWidth()
            .background(if (on) Look.accent else Color.Transparent, Look.corner)
            .ring(focused)
            .clickable(source, null, role = Role.RadioButton, onClick = onClick)
            .semantics { if (on) contentDescription = "$words, chosen" }
            .padding(14.dp, 10.dp),
    ) { Words(words, color = if (on) Look.onAccent else Look.text, weight = if (on) 600 else 400) }
}
