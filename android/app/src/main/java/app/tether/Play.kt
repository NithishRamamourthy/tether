package app.tether

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement as Spread
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

private val glass = Color(0xb32a1c2b)
private val STRIP = 52.dp

/** What lies on top of the picture while playing. */
@Composable
fun PlayOverlay(pc: Pc, view: PlayView, realPad: Boolean, brand: Brand, leave: () -> Unit) {
    val choices = Model.choices
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val keyboard = WindowInsets.ime.getBottom(density)
    val cut = WindowInsets.displayCutout
    val pad = Model.game && choices.showPad && !realPad && !Model.typing && !Board.open && !Model.tv
    val strip = with(density) { STRIP.roundToPx() }
    val arrangement = Arrangement(
        pad,
        choices.over,
        when {
            Model.typing -> keyboard + strip
            Board.open -> with(density) { Board.HEIGHT.roundToPx() }
            else -> 0
        },
        cut.getLeft(density, direction),
        cut.getTop(density),
        cut.getRight(density, direction),
    )
    val shape = Model.picture
    // Read here, because a change that is only seen inside SideEffect does not run it again.
    val sticks = choices.sticks
    SideEffect {
        view.arrangement = arrangement
        view.shape = shape
        view.pad.over = choices.over
        view.pad.size = choices.padSize
        view.pad.solid = choices.padSolid
        view.pad.inset = maxOf(arrangement.cutLeft, arrangement.cutRight).toFloat()
        view.pad.shown = pad
        view.pad.sticks = sticks
    }
    LaunchedEffect(Model.typing) {
        if (Model.typing) view.typing.show() else view.typing.hide()
    }
    LaunchedEffect(Unit) {
        // Nothing on the picture would show the way.
        if (Model.tv) Model.note = if (realPad) "Hold ${nameOf(PadState.START, brand)} for the menu." else "Press Back for the menu."
    }
    // The user can also close the keyboard itself.
    var opened by remember { mutableStateOf(false) }
    LaunchedEffect(keyboard > 0) {
        if (keyboard > 0) {
            opened = true
        } else if (opened) {
            opened = false
            Model.typing = false
            Keyboard.letGo()
        }
    }
    // Closes the keyboard, then asks, then leaves. Nobody may get stuck here.
    BackHandler {
        when {
            Model.typing -> {
                Model.typing = false
                Keyboard.letGo()
            }
            Model.panel -> {
                Model.panel = false
                if (!Model.calmPanel) leave()
            }
            else -> Model.openPanel(false)
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val upright = maxHeight > maxWidth
        val inset = with(density) { maxOf(arrangement.cutLeft, arrangement.cutRight).toDp() }
        val unit = PadView.unit((maxWidth - inset * 2).value, maxHeight.value).dp
        when {
            Board.open -> Unit
            // Nothing there can be touched, and the menu has everything.
            Model.tv -> Unit
            Model.typing -> KeyStrip(
                Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = with(density) { keyboard.toDp() }),
            )
            pad -> Row(
                Modifier.align(Alignment.BottomCenter).padding(bottom = unit * 0.5f),
                Spread.spacedBy(unit * 1.2f),
            ) {
                val size = Modifier.size(maxOf(unit * 5.6f, 40.dp), unit * PadView.ROW)
                val ground = if (choices.over) glass else Color(0xff5d405b)
                if (!choices.over) IconButton(Icons.VIEW, "View button", size, false, ground, unit * 2.8f) { view.pad.click(PadState.BACK) }
                Tools(true, realPad, size, ground, unit.value * 2.8f)
                if (!choices.over) IconButton(Icons.MENU, "Menu button", size, false, ground, unit * 2.8f) { view.pad.click(PadState.START) }
            }
            upright -> {
                Words(
                    if (choices.direct) "Touch the picture itself" else "Trackpad: tap to click, two fingers to scroll",
                    Modifier.align(Alignment.BottomCenter).padding(bottom = 96.dp),
                    size = 14.sp,
                    color = Look.quiet,
                )
                Row(
                    Modifier.align(Alignment.BottomCenter).safeDrawingPadding().padding(bottom = 20.dp),
                    Spread.spacedBy(12.dp),
                ) { Tools(false, realPad, Modifier.size(64.dp, 48.dp), Look.soft, 26f) }
            }
            else -> Column(
                Modifier.align(Alignment.CenterEnd).padding(end = 8.dp + inset),
                Spread.spacedBy(10.dp),
            ) { Tools(false, realPad, Modifier.size(48.dp), glass, 24f) }
        }
        if (choices.measure) Measurements(Modifier.align(Alignment.TopCenter).padding(top = if (pad && choices.over) unit * 8.5f else 6.dp))
        Model.status?.let {
            Words(
                it,
                Modifier
                    .align(if (upright || Model.typing) Alignment.TopCenter else Alignment.Center)
                    .padding(top = if (upright) 130.dp else if (Model.typing) 40.dp else 0.dp)
                    .background(Look.ground, Look.corner)
                    .padding(22.dp, 14.dp),
            )
        }
        Model.note?.let {
            LaunchedEffect(it) {
                delay(7000)
                Model.note = null
            }
            Words(
                it,
                Modifier
                    .align(Alignment.TopCenter)
                    .safeDrawingPadding()
                    .padding(12.dp)
                    .widthIn(max = 440.dp)
                    .background(Look.ground, Look.corner)
                    .padding(18.dp, 12.dp),
                size = 14.sp,
            )
        }
        if (Model.panel) Panel(pc, view, realPad, brand, leave)
    }
}

@Composable
private fun Tools(pad: Boolean, realPad: Boolean, size: Modifier, ground: Color, icon: Float) {
    val choices = Model.choices
    // With a real controller there is nothing to show.
    if (!realPad) IconButton(Icons.PAD, "Gamepad", size, pad, ground, icon.dp) {
        choices.showPad = !pad
        if (!pad) Model.game = true
    }
    IconButton(Icons.KEYS, "Keyboard", size, false, ground, icon.dp) { Model.typing = true }
    IconButton(Icons.MORE, "Session", size, false, ground, icon.dp) { Model.openPanel(false) }
}

@Composable
private fun Measurements(modifier: Modifier) {
    var words by remember { mutableStateOf("") }
    LaunchedEffect(Unit) {
        while (true) {
            delay(1000)
            words = Core.stats()?.let { (fps, mbps, delay, here, trip) ->
                "%.0f fps   %.0f Mbit/s   delay %.1f ms, %.1f of them here   network %.1f ms".format(fps, mbps, delay, here, trip)
            } ?: ""
        }
    }
    if (words.isNotEmpty()) {
        Words(words, modifier.background(glass, RoundedCornerShape(50)).padding(12.dp, 4.dp), size = 12.sp, lines = 1)
    }
}

/** The keys that Android's keyboard does not have. */
@Composable
private fun KeyStrip(modifier: Modifier) {
    Row(
        modifier.fillMaxWidth().height(STRIP).background(Look.deep).padding(6.dp),
        Spread.spacedBy(6.dp),
    ) {
        // Always in sight, however far the others are scrolled.
        StripKey("Done", true) {
            Model.typing = false
            Keyboard.letGo()
        }
        Row(Modifier.horizontalScroll(rememberScrollState()), Spread.spacedBy(6.dp)) {
            for (key in Keyboard.first) StripKey(key.name) { Keyboard.press(key) }
            for (key in Keyboard.held) StripKey(key.name, key in Keyboard.waiting) { Keyboard.hold(key) }
            for (key in Keyboard.others) StripKey(key.name) { Keyboard.press(key) }
        }
    }
}

@Composable
private fun StripKey(name: String, on: Boolean = false, press: () -> Unit) {
    Box(
        Modifier
            .fillMaxHeight()
            .widthIn(min = 44.dp)
            .background(if (on) Look.accent else Look.soft, RoundedCornerShape(10.dp))
            .clickable(onClick = press)
            .padding(horizontal = 12.dp),
        Alignment.Center,
    ) { Words(name, size = 15.sp, color = if (on) Look.onAccent else Look.text, weight = 500, lines = 1) }
}

@Composable
private fun Panel(pc: Pc, view: PlayView, realPad: Boolean, brand: Brand, leave: () -> Unit) {
    val choices = Model.choices
    val first = remember { FocusRequester() }
    val calm = Model.calmPanel
    // The ring must not wander off to what lies behind.
    val inside = Modifier.focusProperties { onExit = { cancelFocusChange() } }.focusGroup()
    if (calm) FirstFocus(first)
    val close = { Model.panel = false }
    Box(
        Modifier
            .fillMaxSize()
            .background(Color(0x801e0e22))
            .pointerInput(Unit) { detectTapGestures { close() } },
        Alignment.CenterEnd,
    ) {
        Column(
            Modifier
                .width(340.dp)
                .fillMaxHeight()
                .background(Look.ground)
                // Touches here must not close it.
                .pointerInput(Unit) { detectTapGestures {} }
                .safeDrawingPadding()
                .then(inside)
                .verticalScroll(rememberScrollState())
                .padding(24.dp, 16.dp),
        ) {
            Title(pc.name, size = 26.sp)
            val disconnect = {
                close()
                leave()
            }
            if (calm) {
                Raised("Go on", Modifier.fillMaxWidth().padding(top = 14.dp, bottom = 14.dp).focusRequester(first), main = true, onClick = close)
            } else {
                Words("Go back once more to disconnect, or tap beside this panel to go on.", Modifier.padding(top = 6.dp, bottom = 14.dp), size = 14.sp, color = Look.quiet)
                Raised("Disconnect", Modifier.fillMaxWidth().padding(bottom = 14.dp), main = true, onClick = disconnect)
            }
            if (calm || realPad) {
                Choice("The controller is for", listOf(false to "Games", true to "The desktop"), Model.desktop) { Model.desktop = it }
                val pressing = Modifier.fillMaxWidth().padding(vertical = 7.dp)
                Raised("Keyboard", pressing) {
                    close()
                    Board.open(Board.Pc)
                }
                Raised("Next window", pressing) {
                    close()
                    Keyboard.hold(Keyboard.held[1])
                    Keyboard.press(Keyboard.first[1])
                }
                Raised("Task Manager", pressing) {
                    close()
                    Keyboard.hold(Keyboard.held[0])
                    Keyboard.hold(Keyboard.held[2])
                    Keyboard.press(Keyboard.first[0])
                }
                if (!Model.desktop) {
                    Raised("Press the Xbox button", pressing) {
                        close()
                        view.pad.click(PadState.GUIDE)
                    }
                }
            }
            if (calm) {
                Switch("Measurements", "", choices.measure) { choices.measure = it }
                Raised("Disconnect", Modifier.fillMaxWidth().padding(vertical = 10.dp), onClick = disconnect)
                if (Model.tv) {
                    Hints(brand, listOf(PadState.A to "Choose", PadState.B to "Go on"), Modifier.padding(vertical = 8.dp))
                    return@Column
                }
            }
            Choice("Touch", listOf(false to "Trackpad", true to "Direct"), choices.direct) { choices.direct = it }
            Switch("On-screen gamepad", "", Model.game && choices.showPad) {
                choices.showPad = it
                if (it) Model.game = true
            }
            if (Model.game && choices.showPad) {
                Switch("Joysticks", "", choices.sticks) { choices.sticks = it }
                Choice("Buttons", listOf(false to "Around", true to "Over"), choices.over) { choices.over = it }
                Raised("Press the Xbox button", Modifier.fillMaxWidth().padding(vertical = 10.dp)) {
                    close()
                    view.pad.click(PadState.GUIDE)
                }
            }
            if (!calm) Switch("Measurements", "", choices.measure) { choices.measure = it }
        }
    }
}

/** For the page where the user moves the buttons. */
@Composable
fun MoveOverlay(pad: PadView) {
    val done = { Model.screen = Screen.Settings }
    BackHandler(onBack = done)
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val cut = WindowInsets.displayCutout
    val inset = maxOf(cut.getLeft(density, direction), cut.getRight(density, direction)).toFloat()
    val choices = Model.choices
    SideEffect {
        pad.over = choices.over
        pad.size = choices.padSize
        pad.solid = choices.padSolid
        pad.sticks = choices.sticks
        pad.inset = inset
    }
    Box(Modifier.fillMaxSize(), Alignment.Center) {
        Column(Modifier.width(230.dp), Spread.spacedBy(16.dp), Alignment.CenterHorizontally) {
            Words("Drag the buttons to where your thumbs are.")
            Raised("Done", Modifier.fillMaxWidth(), main = true, onClick = done)
            Raised("Put them back", Modifier.fillMaxWidth()) {
                choices.putBack(if (choices.over) "over" else "around")
                pad.arrange()
            }
        }
    }
}
