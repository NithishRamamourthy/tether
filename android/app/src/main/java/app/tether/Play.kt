package app.tether

import android.Manifest
import android.content.pm.PackageManager
import android.view.View
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusGroup
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Arrangement as Spread
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.min
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first

/** Lets the picture through a little. */
private val glass get() = Look.ground.copy(alpha = 0.8f)
private val STRIP = 62.dp

/** The row with the name of the PC above the trackpad. */
private val HEAD = 60.dp

/** What lies on top of the picture while playing. */
@Composable
fun PlayOverlay(pc: Pc, view: PlayView, realPad: Boolean, brand: Brand, guide: () -> Boolean, leave: () -> Unit) {
    val choices = Model.choices
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val keyboard = WindowInsets.ime.getBottom(density)
    val cut = WindowInsets.displayCutout
    val pad = Model.game && !Model.second && choices.showPad && !realPad && !Model.typing && !Board.open && !Model.tv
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
        WindowInsets.statusBars.getTop(density) + if (Model.typing) 0 else with(density) { HEAD.roundToPx() },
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

    var moving by remember { mutableStateOf(false) }
    if (moving && pad) {
        DisposableEffect(Unit) {
            view.pad.editing = true
            onDispose { view.pad.editing = false }
        }
        return MoveOverlay(view.pad) { moving = false }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val upright = maxHeight > maxWidth
        val foot = with(density) { arrangement.head.toDp() } + maxWidth * shape.second / shape.first
        Behind(
            if (upright) {
                Scene(0.86f, maxHeight * 0.58f, listOf(0.6f, 0.7f, 0.8f, 0.9f).map { maxHeight * it }, false)
            } else {
                Scene(0.88f, maxHeight + 60.dp, listOf(0.33f, 0.53f, 0.7f, 0.86f).map { maxHeight * it }, false)
            },
        )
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
                Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = unit * 1.2f)
                    .background(if (choices.over) glass else Look.ground, RoundedCornerShape(50))
                    .padding(horizontal = 4.dp),
            ) {
                val size = Modifier.size(54.dp, maxOf(unit * PadView.ROW, 44.dp))
                if (!choices.over) IconButton(Icons.VIEW, "View button", size, ground = Color.Transparent) { view.pad.click(PadState.BACK) }
                Tools(true, realPad, size)
                if (!choices.over) IconButton(Icons.MENU, "Menu button", size, ground = Color.Transparent) { view.pad.click(PadState.START) }
            }
            upright -> TrackpadPage(pc, foot, leave)
            else -> Column(
                Modifier
                    .align(Alignment.CenterEnd)
                    .padding(end = 8.dp + inset)
                    .background(glass, RoundedCornerShape(50))
                    .padding(vertical = 4.dp),
            ) { Tools(false, realPad, Modifier.size(48.dp, 52.dp)) }
        }
        if (Model.typing && upright && maxHeight - foot - with(density) { arrangement.covered.toDp() } > 70.dp) {
            InInk(Look.onSky) { Words("What you type goes to the PC.", Modifier.align(Alignment.TopCenter).padding(top = foot + 20.dp)) }
        }
        if (choices.measure) Measurements(Modifier.align(Alignment.TopCenter).padding(top = if (pad && choices.over) unit * 8.5f else 6.dp))
        Model.status?.let {
            Words(
                it,
                Modifier
                    .align(if (upright || Model.typing) Alignment.TopCenter else Alignment.Center)
                    .padding(top = if (upright) foot / 2 + 20.dp else if (Model.typing) 40.dp else 0.dp)
                    .background(Look.ground, Look.card)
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
                    .align(if (Model.tv) Alignment.BottomStart else Alignment.TopCenter)
                    .safeDrawingPadding()
                    .padding(if (Model.tv) 48.dp else 12.dp, if (Model.tv) 28.dp else 12.dp)
                    .widthIn(max = 440.dp)
                    .background(Look.ground, Look.card)
                    .padding(20.dp, 12.dp),
                size = 15.sp,
            )
        }
        if (Model.panel) Menu(pc, view, realPad, brand, guide, { moving = true }, leave)
    }
}

@Composable
private fun Tools(pad: Boolean, realPad: Boolean, size: Modifier) {
    val choices = Model.choices
    // With a real controller there is nothing to show.
    if (!realPad && !Model.second) IconButton(Icons.PAD, "Gamepad", size, ground = if (pad) Look.soft else Color.Transparent) {
        choices.showPad = !pad
        if (!pad) Model.game = true
    }
    IconButton(Icons.KEYS, "Keyboard", size, ground = Color.Transparent) { Model.typing = true }
    IconButton(Icons.MORE, "Session", size, ground = Color.Transparent) { Model.openPanel(false) }
}

/** The upright phone: the picture above, which ends at [foot], and below it room for the finger. */
@Composable
private fun TrackpadPage(pc: Pc, foot: Dp, leave: () -> Unit) = InInk(Look.onSky) {
    Column(Modifier.fillMaxSize().navigationBarsPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(
            Modifier.statusBarsPadding().height(HEAD).padding(horizontal = 16.dp),
            Spread.spacedBy(8.dp),
            Alignment.CenterVertically,
        ) {
            IconButton(Icons.BACK, "Back", onClick = leave)
            Words(pc.name, Modifier.weight(1f).padding(start = 4.dp), size = 17.sp, weight = 600, lines = 1)
            IconButton(Icons.KEYS, "Keyboard") { Model.typing = true }
            IconButton(Icons.MORE, "Session") { Model.openPanel(false) }
        }
        Spacer(Modifier.height(maxOf(0.dp, foot - HEAD - WindowInsets.statusBars.asPaddingValues().calculateTopPadding())))
        Column(
            Modifier
                .weight(1f)
                .padding(16.dp, 14.dp)
                .fillMaxSize()
                .border(2.dp, Look.onSky.copy(alpha = if (Model.zoomed) 0f else 0.45f), RoundedCornerShape(28.dp))
                .padding(20.dp),
            Spread.Center,
            Alignment.CenterHorizontally,
        ) {
            val direct = Model.direct
            // The picture is behind this then.
            if (!Model.zoomed) {
                val fingers = Model.choices.fingers && Model.touches
                Title(if (fingers) "Touch screen" else if (direct) "Direct touch" else "Trackpad", size = 26.sp)
                Words(
                    when {
                        fingers -> "Every finger counts, as on a touch screen of the PC."
                        direct -> "Touch the picture itself. Pinch to zoom."
                        else -> "Tap to click. Two fingers to scroll, or to zoom. Two-finger tap for a right click."
                    },
                    Modifier.padding(top = 6.dp).widthIn(max = 260.dp),
                    align = TextAlign.Center,
                )
            }
        }
        Row(Modifier.padding(start = 16.dp, end = 16.dp, bottom = 16.dp), Spread.spacedBy(10.dp)) {
            MouseButton("Left", Trackpad.LEFT, Modifier.weight(3f))
            MouseButton("Right", Trackpad.RIGHT, Modifier.weight(2f))
        }
    }
}

/** Stays down as long as the finger, so that one can drag with it. */
@Composable
private fun MouseButton(name: String, button: Int, modifier: Modifier) {
    var down by remember { mutableStateOf(false) }
    // The page can go away under the finger.
    DisposableEffect(Unit) { onDispose { if (down) Core.button(button, false) } }
    Box(
        modifier
            .height(56.dp)
            .background(if (down) Look.accent else Look.ground, RoundedCornerShape(50))
            .pointerInput(button) {
                awaitEachGesture {
                    awaitFirstDown()
                    down = true
                    Core.button(button, true)
                    try {
                        do {
                            val event = awaitPointerEvent()
                            event.changes.forEach { it.consume() }
                        } while (event.changes.any { it.pressed })
                    } finally {
                        down = false
                        Core.button(button, false)
                    }
                }
            }
            .semantics {
                contentDescription = "$name mouse button"
                role = Role.Button
                onClick {
                    Core.button(button, true)
                    Core.button(button, false)
                    true
                }
            },
        Alignment.Center,
    ) { Words(name, color = if (down) Look.onAccent else Look.text, weight = 500) }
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
        modifier.fillMaxWidth().height(STRIP).background(Look.ground, Look.dock).padding(12.dp, 9.dp, 0.dp, 7.dp),
        Spread.spacedBy(8.dp),
    ) {
        // Always in sight, however far the others are scrolled.
        StripKey("Done", true) {
            Model.typing = false
            Keyboard.letGo()
        }
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(end = 12.dp), Spread.spacedBy(8.dp)) {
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
            .widthIn(min = 48.dp)
            .clip(RoundedCornerShape(50))
            .background(if (on) Look.accent else Look.soft)
            .clickable(role = Role.Button, onClick = press)
            .padding(horizontal = 15.dp),
        Alignment.Center,
    ) { Words(name, size = 15.sp, color = if (on) Look.onAccent else Look.text, weight = if (on) 600 else 500, lines = 1) }
}

/** What one can do besides playing. It floats over the picture. */
@Composable
private fun Menu(pc: Pc, view: PlayView, realPad: Boolean, brand: Brand, guide: () -> Boolean, move: () -> Unit, leave: () -> Unit) {
    val choices = Model.choices
    val first = remember { FocusRequester() }
    val calm = Model.calmPanel
    // The ring must not wander off to what lies behind.
    val inside = Modifier.focusProperties { onExit = { cancelFocusChange() } }.focusGroup()
    if (calm) FirstFocus(first)
    val close = { Model.panel = false }
    val away = remember { Animatable(1f) }
    LaunchedEffect(Unit) { away.animateTo(0f, tween(280, easing = SETTLE)) }
    Box(
        Modifier
            .fillMaxSize()
            .background(Color(0xa6120a14))
            .pointerInput(Unit) { detectTapGestures { close() } }
            .safeDrawingPadding()
            .padding(if (Model.tv) 24.dp else 12.dp),
        Alignment.TopEnd,
    ) {
        Column(
            Modifier
                .graphicsLayer { translationX = 40.dp.toPx() * away.value }
                .width(if (Model.tv) 340.dp else 310.dp)
                .background(Look.ground, RoundedCornerShape(28.dp))
                // Touches here must not close it.
                .pointerInput(Unit) { detectTapGestures {} }
                .then(inside)
                .verticalScroll(rememberScrollState())
                .padding(20.dp, 18.dp),
            Spread.spacedBy(8.dp),
        ) {
            val wide = Modifier.fillMaxWidth()
            Title(pc.name, size = 25.sp, lines = 1)
            if (!calm) Words("Go back once more to disconnect.", size = 14.sp, color = Look.quiet)
            Pill("Go on", wide.focusRequester(first), main = true, onClick = close)
            if (calm || realPad) {
                Choice("The controller is for", listOf(false to "Games", true to "The desktop"), Model.desktop) { Model.desktop = it }
                Pill("Keyboard", wide) {
                    close()
                    Board.open(Board.Pc)
                }
                Row(horizontalArrangement = Spread.spacedBy(8.dp)) {
                    Pill("Next window", Modifier.weight(1f), small = true) {
                        close()
                        Keyboard.hold(Keyboard.held[1])
                        Keyboard.press(Keyboard.first[1])
                    }
                    Pill("Task Manager", Modifier.weight(1f), small = true) {
                        close()
                        Keyboard.hold(Keyboard.held[0])
                        Keyboard.hold(Keyboard.held[2])
                        Keyboard.press(Keyboard.first[0])
                    }
                }
            }
            val (shown, count) = Model.displays
            if (count > 1) Pill("Screen ${shown + 1} of $count", wide) {
                // That ends the view of a single window, too.
                Model.oneWindow = false
                Core.show((shown + 1) % count)
            }
            if (Model.hasWindows) {
                Pill(if (Model.oneWindow) "Show the whole screen" else "Only the window in front", wide) { Core.oneWindow(!Model.oneWindow) }
            }
            if (Model.hears) MicrophoneSwitch()
            val showsPad = Model.game && !Model.second && choices.showPad && !Model.tv
            if (!Model.tv) {
                val ways = listOf("Trackpad", "Mouse", "Fingers").take(if (Model.touches) 3 else 2)
                val way = if (choices.fingers && Model.touches) 2 else if (Model.direct) 1 else 0
                Choice("Touch", ways.mapIndexed { index, name -> index to name }.drop(if (Model.second) 1 else 0), way) {
                    choices.fingers = it == 2
                    if (it != 2) choices.direct = it == 1
                }
                if (!Model.second) {
                    Switch("On-screen gamepad", "", Model.game && choices.showPad) {
                        choices.showPad = it
                        if (it) Model.game = true
                    }
                }
                if (showsPad) {
                    Switch("Joysticks", "", choices.sticks) { choices.sticks = it }
                    Choice("Buttons", listOf(false to "Around", true to "Over"), choices.over) { choices.over = it }
                    if (!realPad) {
                        Pill("Move the buttons", wide) {
                            close()
                            move()
                        }
                    }
                }
            }
            if (showsPad || (calm || realPad) && !Model.desktop) {
                val sony = realPad && brand == Brand.SONY && choices.playstation && Model.hasPlaystation
                Pill(if (sony) "Press the PS button" else "Press the Xbox button", wide) {
                    close()
                    if (!guide()) view.pad.click(PadState.GUIDE)
                }
            }
            Switch("Measurements", "", choices.measure) { choices.measure = it }
            Pill("Disconnect", wide, bad = true) {
                close()
                leave()
            }
        }
    }
}

/** Over the buttons while the user moves them. */
@Composable
fun MoveOverlay(pad: PadView, done: () -> Unit) {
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
        Column(
            Modifier.width(270.dp).background(Look.ground, RoundedCornerShape(28.dp)).padding(20.dp),
            Spread.spacedBy(10.dp),
            Alignment.CenterHorizontally,
        ) {
            Words("Drag the buttons to where your thumbs are.", Modifier.padding(bottom = 4.dp), align = TextAlign.Center)
            Pill("Done", Modifier.fillMaxWidth(), main = true, onClick = done)
            Pill("Put them back", Modifier.fillMaxWidth()) {
                choices.putBack(if (choices.over) "over" else "around")
                pad.arrange()
            }
        }
    }
}

/** Asks for the permission when it is turned on for the first time. */
@Composable
private fun MicrophoneSwitch() {
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { Model.speak(it) }
    Switch("Microphone", "Programs on the PC hear you", Model.speaks) {
        val may = context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (!it || may) Model.speak(it) else ask.launch(Manifest.permission.RECORD_AUDIO)
    }
}
