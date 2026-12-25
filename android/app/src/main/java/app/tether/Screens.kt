package app.tether

import android.graphics.BitmapFactory
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext

/** What was last on the PC's screen, or null. */
@Composable
private fun lastPicture(pc: Pc?): ImageBitmap? {
    var picture by remember { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(pc, Model.pictures) {
        picture = withContext(Dispatchers.IO) {
            pc?.let { BitmapFactory.decodeFile(Model.pictureOf(it.id).path)?.asImageBitmap() }
        }
    }
    return picture
}

/** A dark frame, like the edge of a console's screen. */
@Composable
private fun Framed(picture: ImageBitmap?, modifier: Modifier) {
    val shape = RoundedCornerShape(16.dp)
    Box(
        modifier
            .border(1.dp, Color(0x808d5f7c), RoundedCornerShape(24.dp))
            .background(Color(0xff160b18), RoundedCornerShape(24.dp))
            .padding(9.dp)
            .clip(shape),
    ) {
        if (picture == null) {
            Wallpaper(Modifier.fillMaxSize(), shade = 0f)
        } else {
            Image(picture, "The PC's screen when you left it", Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        }
    }
}

@Composable
fun Home() {
    val pc = Model.chosen
    val picture = lastPicture(pc)
    LaunchedEffect(pc) {
        while (pc != null) {
            if (Model.waking == null) Core.look(pc.id)
            delay(5000)
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth > maxHeight
        Wallpaper(Modifier.fillMaxSize(), shift = if (wide) 0f else 330f)
        if (wide) {
            Framed(
                picture,
                Modifier
                    .align(Alignment.CenterStart)
                    .padding(start = maxWidth * 0.52f)
                    // Wider than there is room, so that it runs off the edge.
                    .wrapContentWidth(Alignment.Start, unbounded = true)
                    .size(maxWidth * 0.56f, maxWidth * 0.315f),
            )
            Column(
                Modifier
                    .safeDrawingPadding()
                    .padding(start = 28.dp, top = 68.dp, bottom = 8.dp)
                    .fillMaxHeight()
                    .widthIn(max = maxWidth * 0.38f)
                    .verticalScroll(rememberScrollState()),
                Arrangement.Center,
            ) { HomeWords(pc, 40.sp) }
        } else {
            Framed(
                picture,
                Modifier
                    .padding(start = 26.dp, top = maxHeight * 0.17f)
                    .wrapContentWidth(Alignment.Start, unbounded = true)
                    .size(maxWidth * 1.15f, maxWidth * 0.68f),
            )
            Column(
                Modifier
                    .align(Alignment.BottomStart)
                    .safeDrawingPadding()
                    .padding(26.dp)
                    .widthIn(max = 460.dp),
            ) { HomeWords(pc, 50.sp) }
        }
        Row(
            Modifier.safeDrawingPadding().fillMaxWidth().padding(26.dp, 12.dp, 14.dp, 0.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Words("Tether", size = 19.sp, weight = 600)
            Spacer(Modifier.weight(1f))
            IconButton(Icons.GEAR, "Settings", Modifier.size(52.dp)) { Model.screen = Screen.Settings }
        }
    }
}

@Composable
private fun HomeWords(pc: Pc?, size: TextUnit) {
    val first = remember { FocusRequester() }
    Title(pc?.name ?: "Your PC, here", size = if (pc == null) size * 0.88f else size)
    val waking = pc != null && Model.waking == pc.id
    val words = Model.problem ?: when {
        pc == null -> "Pair this device with Tether on your PC once. Then play, type and use the mouse from here."
        waking -> "Waking it. This can take a minute."
        pc.id in Model.found -> "Awake, on your network"
        pc.id in Model.awake -> "Awake"
        else -> "Asleep, or on another network"
    }
    Words(words, Modifier.padding(top = 12.dp, bottom = 20.dp), color = Look.quiet)
    if (pc == null) {
        Raised("Pair a PC", Modifier.fillMaxWidth().focusRequester(first), main = true) { openPairing() }
        return
    }
    Raised("Play", Modifier.fillMaxWidth().focusRequester(first), main = true) {
        Model.play(pc, true)
    }
    Row(Modifier.padding(top = 18.dp), Arrangement.spacedBy(14.dp)) {
        Raised("Trackpad", Modifier.weight(1f)) {
            Model.play(pc, false)
        }
        when {
            waking -> Raised("Stop waking", Modifier.weight(1f)) { Model.stopWaking() }
            pc.id in Model.found || pc.id in Model.awake ->
                Raised("Pair a PC", Modifier.weight(1f)) { openPairing() }
            else -> Raised("Wake", Modifier.weight(1f)) { Model.wake(pc) }
        }
    }
    val others = Model.devices.filter { it != pc }
    if (others.isNotEmpty()) {
        Words("Your other PCs", Modifier.padding(top = 22.dp), size = 14.sp, color = Look.quiet)
        for (other in others.take(3)) {
            Raised(other.name, Modifier.fillMaxWidth().padding(top = 10.dp)) {
                Model.choices.last = other.id
                Model.problem = null
            }
        }
    }
}

private fun openPairing() {
    Model.problem = null
    Model.pairing = Pairing.Idle
    Model.screen = Screen.Pair
}

/** A page with a title and a way back. */
@Composable
private fun Page(title: String, back: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = back)
    Box(Modifier.fillMaxSize().background(Look.ground), Alignment.TopCenter) {
        Column(
            Modifier
                .safeDrawingPadding()
                .imePadding()
                .widthIn(max = 560.dp)
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(24.dp, 8.dp),
        ) {
            IconButton(Icons.BACK, "Back", Modifier.size(48.dp), size = 28.dp, onClick = back)
            Title(title, Modifier.padding(top = 10.dp, bottom = 14.dp))
            content()
        }
    }
}

@Composable
private fun Field(
    value: String,
    hint: String,
    modifier: Modifier = Modifier,
    options: KeyboardOptions,
    done: () -> Unit,
    change: (String) -> Unit,
) {
    BasicTextField(
        value,
        change,
        modifier
            .fillMaxWidth()
            .background(Look.deep, Look.corner)
            .border(1.dp, Color(0xff8d5f7c), Look.corner)
            .padding(18.dp, 16.dp)
            .semantics { contentDescription = hint },
        textStyle = TextStyle(Look.text, 18.sp, fontFamily = Look.plain),
        cursorBrush = SolidColor(Look.accent),
        singleLine = true,
        keyboardOptions = options,
        keyboardActions = KeyboardActions { done() },
    ) { field ->
        if (value.isEmpty()) Words(hint, size = 18.sp, color = Look.quiet)
        field()
    }
}

@Composable
fun PairPage() {
    var target by remember { mutableStateOf<Pc?>(null) }
    var address by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    val chosen = target
    val back = {
        if (chosen != null) {
            target = null
            code = ""
            Model.pairing = Pairing.Idle
        } else {
            Model.screen = Screen.Home
        }
    }
    val number = KeyboardOptions(keyboardType = KeyboardType.NumberPassword, imeAction = ImeAction.Done)
    if (chosen == null) {
        Page("Pair a PC", back) {
            val new = Model.found.values.filter { pc -> Model.devices.none { it.id == pc.id } }
            if (new.isEmpty()) {
                Words("Looking for PCs on this network. Tether has to be open on the PC, with \"Allow connections\" on.", color = Look.quiet)
            } else {
                Words("Choose your PC.", color = Look.quiet)
            }
            for (pc in new.sortedBy { it.name }) {
                Raised(pc.name, Modifier.fillMaxWidth().padding(top = 14.dp), main = new.size == 1) { target = pc }
            }
            Words("It is not in the list?", Modifier.padding(top = 34.dp, bottom = 4.dp), weight = 600)
            Words("Type its address. With Tailscale, that is the PC's name or number there.", Modifier.padding(bottom = 12.dp), size = 14.sp, color = Look.quiet)
            val go = { if (address.isNotBlank()) target = Pc(address.trim(), address.trim()) }
            val uri = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next, autoCorrectEnabled = false)
            Field(address, "Address", options = uri, done = go) { address = it.take(100) }
            Raised("Continue", Modifier.fillMaxWidth().padding(top = 14.dp), enabled = address.isNotBlank(), onClick = go)
        }
        return
    }
    Page(chosen.name, back) {
        val field = remember { FocusRequester() }
        LaunchedEffect(Unit) { field.requestFocus() }
        Words("On the PC, choose \"Show a code\" next to \"Pairing code\", and type the six digits here.", Modifier.padding(bottom = 16.dp), color = Look.quiet)
        val busy = Model.pairing == Pairing.Busy
        val go = {
            if (code.length == 6 && !busy) {
                Model.pairing = Pairing.Busy
                Core.pair(chosen.id, code)
            }
        }
        Field(code, "Six digits", Modifier.focusRequester(field), number, go) { new ->
            code = new.filter(Char::isDigit).take(6)
            if (Model.pairing is Pairing.Failed) Model.pairing = Pairing.Idle
        }
        (Model.pairing as? Pairing.Failed)?.let {
            Words(it.reason, Modifier.padding(top = 12.dp), color = Look.accent)
        }
        Raised(
            if (busy) "Pairing" else "Pair",
            Modifier.fillMaxWidth().padding(top = 16.dp),
            main = true,
            enabled = code.length == 6 && !busy,
            onClick = go,
        )
    }
}

@Composable
private fun Slider(name: String, shown: String, value: Float, range: ClosedFloatingPointRange<Float>, change: (Float) -> Unit) {
    val span = range.endInclusive - range.start
    Column(Modifier.padding(vertical = 10.dp)) {
        Row {
            Words(name, Modifier.weight(1f), weight = 600)
            Words(shown, color = Look.quiet)
        }
        Box(
            Modifier
                .fillMaxWidth()
                .height(40.dp)
                .semantics {
                    contentDescription = name
                    progressBarRangeInfo = ProgressBarRangeInfo(value, range)
                    setProgress { change(it.coerceIn(range)); true }
                }
                .pointerInput(range) {
                    detectTapGestures { change(range.start + span * (it.x / size.width).coerceIn(0f, 1f)) }
                }
                .pointerInput(range) {
                    detectHorizontalDragGestures { point, _ ->
                        change(range.start + span * (point.position.x / size.width).coerceIn(0f, 1f))
                    }
                }
                .drawBehind {
                    val line = 5.dp.toPx()
                    val radius = 11.dp.toPx()
                    val at = radius + (size.width - 2 * radius) * (value - range.start) / span
                    val top = (size.height - line) / 2
                    val round = CornerRadius(line)
                    drawRoundRect(Look.soft, Offset(0f, top), Size(size.width, line), round)
                    drawRoundRect(Look.accent, Offset(0f, top), Size(at, line), round)
                    drawCircle(Look.accent, radius, Offset(at, size.height / 2))
                },
        )
    }
}

@Composable
private fun Section(name: String) = Title(name, Modifier.padding(top = 26.dp, bottom = 4.dp), size = 24.sp)

@Composable
fun SettingsPage() {
    val choices = Model.choices
    Page("Settings", { Model.screen = Screen.Home }) {
        Section("Gamepad")
        Switch("On-screen gamepad", "It also hides by itself while a real controller is connected", choices.showPad) { choices.showPad = it }
        if (choices.showPad) Switch("Joysticks", "Off leaves only the buttons on the screen", choices.sticks) { choices.sticks = it }
        Choice("Buttons", listOf(false to "Around the game", true to "Over the game"), choices.over) { choices.over = it }
        Slider("Size", "${(choices.padSize * 100).toInt()} %", choices.padSize, 0.75f..1.25f) { choices.padSize = it }
        if (choices.over) {
            Slider("See-through", "${100 - (choices.padSolid * 100).toInt()} %", 1 - choices.padSolid, 0.1f..0.9f) { choices.padSolid = 1 - it }
        }
        Switch("Vibration", "The phone buzzes with the buttons and the game", choices.vibrate) { choices.vibrate = it }
        Raised("Move the buttons", Modifier.fillMaxWidth().padding(top = 10.dp)) { Model.screen = Screen.MoveButtons }

        Section("Trackpad")
        Slider("Speed", "${(choices.speed * 100).toInt()} %", choices.speed, 0.4f..2.5f) { choices.speed = it }

        Section("Picture and sound")
        Choice(
            "Most data per second",
            listOf(0 to "Auto", 10 to "10", 20 to "20", 40 to "40", 80 to "80 Mbit"),
            choices.mbps,
        ) { choices.mbps = it }
        Choice("Pictures per second", listOf(0 to "As the screen", 60 to "60", 30 to "30"), choices.fps) { choices.fps = it }
        Switch("Sound", "Play the PC's sound here", choices.sound) { choices.sound = it }
        Switch("Measurements", "Show the delay while you play", choices.measure) { choices.measure = it }
        Switch("Last picture", "Keep what was on the PC's screen, on this device only", choices.keepPicture) {
            choices.keepPicture = it
            if (!it) Model.deletePictures()
        }

        Section("Paired PCs")
        Words("Away from home, a PC can still be woken if another PC with Tether is awake there and paired with both.", Modifier.padding(vertical = 6.dp), size = 14.sp, color = Look.quiet)
        for (pc in Model.devices) {
            var sure by remember(pc) { mutableStateOf(false) }
            Row(Modifier.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Words(pc.name, Modifier.weight(1f).padding(end = 12.dp), weight = 600, lines = 1)
                Raised(if (sure) "Really forget" else "Forget") {
                    if (sure) Model.forget(pc) else sure = true
                }
            }
        }
        Raised("Pair a PC", Modifier.fillMaxWidth().padding(top = 10.dp)) { openPairing() }
        Spacer(Modifier.height(40.dp))
    }
}
