package app.tether

import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.focusable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.min
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** What was last on the PC's screen, or null. */
@Composable
fun lastPicture(pc: Pc?): ImageBitmap? {
    var picture by remember { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(pc, Model.pictures) {
        picture = withContext(Dispatchers.IO) {
            pc?.let { BitmapFactory.decodeFile(Model.pictureOf(it.id).path)?.asImageBitmap() }
        }
    }
    return picture
}

/** How a PC is, in a few words. */
fun stateOf(pc: Pc) = when {
    Model.waking == pc.id -> "Waking it. This can take a minute."
    pc.id in Model.found -> "Awake, on your network"
    Model.awake[pc.id] == true -> "Awake"
    Model.sleeps(pc) -> "Asleep, or on another network"
    else -> "Looking for it"
}

/** Asks all paired PCs again and again whether they are awake. */
@Composable
fun Looking() = LaunchedEffect(Model.devices) {
    while (true) {
        if (Model.waking == null) for (pc in Model.devices) Core.look(pc.id)
        delay(5000)
    }
}

/** The lower part of a page, on which one presses things. The landscape goes on behind it. */
@Composable
fun Dock(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) = Column(
    modifier
        .fillMaxWidth()
        .background(Look.ground, Look.dock)
        // So that nothing below feels the finger.
        .pointerInput(Unit) {}
        .navigationBarsPadding(),
    horizontalAlignment = Alignment.CenterHorizontally,
    content = content,
)

@Composable
fun Home() {
    val pc = Model.chosen
    val picture = lastPicture(pc)
    val asleep = Model.sleeps(pc)
    var dock by remember { mutableStateOf(0.dp) }
    val density = LocalDensity.current
    Looking()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val floor = maxHeight - dock
        if (dock > 0.dp) {
            Behind(Scene(0.2f, if (asleep) maxHeight + 60.dp else floor * 0.56f, listOf(0.62f, 0.735f, 0.855f, 1.05f).map { floor * it }, asleep))
        }
        InInk(Look.onSky) {
            Column(
                Modifier.fillMaxWidth().padding(bottom = dock).height(maxOf(floor, 0.dp)).statusBarsPadding(),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Row(Modifier.fillMaxWidth().padding(22.dp, 6.dp, 16.dp, 0.dp), verticalAlignment = Alignment.CenterVertically) {
                    Words("Tether", Modifier.weight(1f), size = 17.sp, weight = 600)
                    IconButton(Icons.GEAR, "Settings") { Model.screen = Screen.Settings }
                }
                Title(pc?.name ?: "Your PC, here", Modifier.padding(24.dp, 16.dp, 24.dp, 0.dp), align = TextAlign.Center)
                Words(
                    Model.problem ?: pc?.let(::stateOf) ?: "Pair this phone with Tether on your PC once. Then play, type and use the mouse from here.",
                    Modifier.padding(24.dp, 5.dp).widthIn(max = 460.dp).semantics { liveRegion = LiveRegionMode.Polite },
                    align = TextAlign.Center,
                )
                Model.newer?.let {
                    Words("This app is older than Tether $it on your PC, so update it soon.", Modifier.padding(24.dp, 2.dp).widthIn(max = 460.dp), align = TextAlign.Center)
                }
                PcPicture(
                    pc?.name ?: "A PC", picture, asleep,
                    Modifier.weight(1f).padding(start = 30.dp, top = 12.dp, end = 30.dp, bottom = 44.dp).widthIn(max = 460.dp).fillMaxSize(),
                )
            }
        }
        Dock(Modifier.align(Alignment.BottomCenter).onSizeChanged { dock = with(density) { it.height.toDp() } }) { HomeButtons(pc, asleep) }
    }
}

@Composable
private fun HomeButtons(pc: Pc?, asleep: Boolean) {
    val wide = Modifier.padding(horizontal = 18.dp).widthIn(max = 460.dp).fillMaxWidth()
    Spacer(Modifier.height(18.dp))
    if (pc == null) {
        Pill("Pair a PC", wide.padding(bottom = 18.dp), main = true) { openPairing() }
        if (Model.tvs.isNotEmpty()) Chips(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(14.dp, 0.dp, 14.dp, 10.dp))
        return
    }
    when {
        Model.waking == pc.id -> Pill("Stop waking", wide, main = true) { Model.stopWaking() }
        asleep -> Pill("Wake", wide, main = true) { Model.wake(pc) }
        else -> Pill("Play", wide, main = true) { Model.play(pc, true) }
    }
    Row(wide.padding(top = 10.dp), Arrangement.spacedBy(10.dp)) {
        Pill("Panel", Modifier.weight(1f), icon = PanelIcons.GRID) {
            Model.problem = null
            Model.choices.last = pc.id
            Model.screen = Screen.Panel(pc)
        }
        Pill("Trackpad", Modifier.weight(1f), icon = Icons.TRACKPAD) { Model.play(pc, false) }
    }
    if (!asleep) Pill("Second monitor", wide.padding(top = 10.dp)) { Model.play(pc, true, desktop = true, second = true) }
    Box(Modifier.padding(top = 14.dp).fillMaxWidth().height(1.dp).background(Look.line))
    Chips(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(14.dp, 10.dp))
}

/** All paired PCs, and the way to another one. */
@Composable
fun Chips(modifier: Modifier, arrangement: Arrangement.Horizontal = Arrangement.spacedBy(4.dp)) = Row(modifier, arrangement, Alignment.CenterVertically) {
    val chosen = Model.chosen
    for (pc in Model.pcs) {
        val state = if (Model.waking == pc.id) "Waking" else if (Model.sleeps(pc)) "Asleep" else if (pc.id in Model.found || Model.awake[pc.id] == true) "Awake" else "Looking"
        Chip(Icons.PC, pc.name, state, pc == chosen) {
            Model.choices.last = pc.id
            Model.problem = null
        }
    }
    if (!Model.tv) for (tv in Model.tvs) Chip(Icons.TV, tv.name, "Remote", null) { Model.screen = Screen.Remote(tv) }
    Chip(Icons.ADD, if (Model.tv) "Pair a PC" else "Pair a device", null, null) { openPairing() }
}

@Composable
private fun Chip(icon: String, name: String, about: String?, chosen: Boolean?, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val press = if (chosen == null) {
        Modifier.clickable(source, null, role = Role.Button, onClick = onClick)
    } else {
        Modifier.selectable(chosen, source, null, role = Role.RadioButton, onClick = onClick)
    }
    Row(
        Modifier
            .ring(focused, 16.dp)
            .background(if (chosen == true) Look.soft else Color.Transparent, RoundedCornerShape(16.dp))
            .then(press)
            .heightIn(min = 54.dp)
            .padding(13.dp, 4.dp),
        Arrangement.spacedBy(10.dp),
        Alignment.CenterVertically,
    ) {
        Icon(icon, 24.dp)
        Column {
            Words(name, Modifier.widthIn(max = 190.dp), size = 15.sp, lines = 1)
            if (about != null) Words(about, size = 13.sp, color = Look.quiet, lines = 1)
        }
    }
}

fun openPairing() {
    Model.problem = null
    Model.pairing = Pairing.Idle
    Model.screen = Screen.Pair
}

/**
 * A page in the way of the device. Without a [title] it is one of the main pages of the TV. The
 * ring begins at [start], or at the top.
 */
@Composable
fun AnyPage(
    title: String?,
    brand: Brand,
    back: () -> Unit,
    start: FocusRequester? = null,
    jump: List<String> = emptyList(),
    content: @Composable ColumnScope.() -> Unit,
) = if (Model.tv) TvPage(title, brand, back, start, content) else Page(title ?: "", back, jump, content)

/** Where the sections of a page begin, so that one can jump there. */
private val LocalSpots = compositionLocalOf<MutableMap<String, Int>?> { null }

/** A page with a title and a way back in the landscape, and all else on a sheet. It can [jump] to its sections. */
@Composable
fun Page(title: String, back: () -> Unit, jump: List<String> = emptyList(), content: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = back)
    val pc = Model.chosen
    val asleep = Model.sleeps(pc)
    val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val hills = listOf(84.dp, 108.dp, 132.dp, 152.dp).map { top + it }
    val spots = remember { mutableMapOf<String, Int>() }
    val scroll = rememberScrollState()
    val scope = rememberCoroutineScope()
    BoxWithConstraints(Modifier.fillMaxSize().pointerInput(Unit) {}) {
        // Over the PC, where no title goes.
        Behind(Scene(0.87f, if (asleep) maxHeight + 60.dp else top + 36.dp, hills, asleep, 25.dp))
        Box(Modifier.fillMaxWidth().padding(top = top).height(162.dp)) {
            Row(Modifier.padding(start = 16.dp, top = 4.dp, end = 152.dp), Arrangement.spacedBy(12.dp)) {
                IconButton(Icons.BACK, "Back", onClick = back)
                InInk(Look.onSky) { Title(title, Modifier.padding(top = 9.dp).semantics { heading() }, 26.sp, 3) }
            }
            PcPicture(pc?.name ?: "A PC", lastPicture(pc), asleep, Modifier.align(Alignment.BottomEnd).padding(end = 20.dp).size(124.dp, 84.dp))
        }
        Column(
            Modifier.risen().padding(top = top + 162.dp).fillMaxSize().background(Look.ground, Look.dock).imePadding(),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (jump.isNotEmpty()) {
                Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(start = 9.dp, top = 10.dp, end = 9.dp)) {
                    for (name in jump) {
                        Box(
                            Modifier
                                .clip(RoundedCornerShape(50))
                                .clickable(role = Role.Button) { scope.launch { scroll.animateScrollTo(spots[name] ?: 0) } }
                                .heightIn(min = 46.dp)
                                .padding(horizontal = 11.dp),
                            Alignment.Center,
                        ) { Words(name, size = 15.sp, color = Look.quiet, lines = 1) }
                    }
                }
            }
            CompositionLocalProvider(LocalSpots provides spots) {
                Column(
                    Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .verticalScroll(scroll)
                        .wrapContentWidth()
                        .widthIn(max = 560.dp)
                        .fillMaxWidth()
                        .padding(20.dp, 20.dp, 20.dp, 40.dp)
                        .navigationBarsPadding(),
                    content = content,
                )
            }
        }
    }
}

/** Comes up a little when it appears. */
@Composable
fun Modifier.risen(): Modifier {
    val away = remember { Animatable(1f) }
    LaunchedEffect(Unit) { away.animateTo(0f, tween(280, easing = SETTLE)) }
    return graphicsLayer { translationY = 40.dp.toPx() * away.value }
}

@Composable
fun Field(
    value: String,
    hint: String,
    modifier: Modifier = Modifier,
    options: KeyboardOptions,
    done: () -> Unit,
    change: (String) -> Unit,
) {
    val digits = options.keyboardType == KeyboardType.NumberPassword
    if (Model.tv) return TvField(value, hint, modifier, digits, done, change)
    BasicTextField(
        value,
        change,
        (if (digits) modifier else modifier.background(Look.soft, RoundedCornerShape(25.dp)).padding(20.dp, 14.dp))
            .fillMaxWidth()
            .semantics { contentDescription = hint },
        textStyle = TextStyle(if (digits) Color.Transparent else Look.text, 17.sp, fontFamily = Look.plain),
        cursorBrush = SolidColor(if (digits) Color.Transparent else Look.accent),
        singleLine = true,
        keyboardOptions = options,
        keyboardActions = KeyboardActions { done() },
    ) { field ->
        if (digits) Digits(value, true) else if (value.isEmpty()) Words(hint, size = 17.sp, color = Look.quiet)
        field()
    }
}

/** The six digits of a code. The next one has a frame. */
@Composable
private fun Digits(code: String, typing: Boolean) = Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(7.dp)) {
    for (i in 0..5) {
        val next = typing && i == code.length
        Box(
            Modifier
                .weight(1f)
                .height(58.dp)
                .background(Look.soft, RoundedCornerShape(16.dp))
                .border(2.dp, if (next) Look.accent else Color.Transparent, RoundedCornerShape(16.dp)),
            Alignment.Center,
        ) { Title(code.getOrNull(i)?.toString() ?: "", size = 27.sp, lines = 1) }
    }
}

/** A field for our own keyboard, since Android's is made for touch. */
@Composable
private fun TvField(value: String, hint: String, modifier: Modifier, digits: Boolean, done: () -> Unit, change: (String) -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val now by rememberUpdatedState(Triple(value, change, done))
    val sink = remember {
        object : Board.Sink {
            override val digits = digits
            override fun type(text: String) = now.second(now.first + text)
            override fun press(key: Key) {
                when (key.name) {
                    Keyboard.BACKSPACE.name -> now.second(now.first.dropLast(1))
                    "Enter" -> {
                        Board.close()
                        now.third()
                    }
                }
            }
        }
    }
    LaunchedEffect(Unit) { if (digits) Board.open(sink) }
    val typing = Board.sink === sink
    // The keyboard covers half of the TV.
    val sight = remember { BringIntoViewRequester() }
    LaunchedEffect(typing) {
        if (!typing) return@LaunchedEffect
        delay(100)
        sight.bringIntoView()
    }
    val press = Modifier.bringIntoViewRequester(sight).clickable(source, null, role = Role.Button) { Board.open(sink) }.semantics { contentDescription = hint }
    if (digits) return Box(modifier.ring(focused).then(press)) { Digits(value, typing) }
    Row(modifier.fillMaxWidth().ring(focused, 25.dp).background(Look.soft, RoundedCornerShape(25.dp)).then(press).padding(20.dp, 13.dp)) {
        if (value.isEmpty() && !typing) Words(hint, size = 17.sp, color = Look.quiet)
        Words(value, size = 17.sp, lines = 1)
        if (typing) Words("|", size = 17.sp, color = Look.accent)
    }
}

/** A code with which a phone with Tether brings this TV the one of the PC, since a TV has no camera. */
@Composable
private fun ByPhone() {
    var request by remember { mutableStateOf<String?>(null) }
    val pairing = Model.pairing
    // It works once.
    LaunchedEffect(pairing is Pairing.Failed) { request = Core.showRequest() }
    DisposableEffect(Unit) { onDispose(Core::hideRequest) }
    Row(Modifier.padding(bottom = 24.dp), Arrangement.spacedBy(24.dp), Alignment.CenterVertically) {
        request?.let { Code(it, "A code for the phone's camera", 200.dp) }
        Column(Modifier.weight(1f)) {
            Section("With your phone", true)
            Words("In Tether on the phone, choose to pair a PC and then \"Scan a code\". Scan this one first, and then the one on the PC.", size = 15.sp, color = Look.quiet)
            if (pairing == Pairing.Busy) Entry("Pairing", icon = PanelIcons.BUSY) {}
            if (pairing is Pairing.Failed) Words(pairing.reason, Modifier.padding(top = 10.dp), color = Look.bad)
        }
    }
}

@Composable
fun PairPage(brand: Brand) {
    var target by remember { mutableStateOf<Pc?>(null) }
    var address by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var scanning by remember { mutableStateOf(false) }
    if (scanning) return ScanPage(brand) {
        scanning = false
        Model.pairing = Pairing.Idle
    }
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
        AnyPage("Pair a PC", brand, back) {
            val new = Model.found.values.filter { pc -> Model.devices.none { it.id == pc.id } && Model.kinds[pc.id] != "phone" && !(Model.tv && Model.kinds[pc.id] == "tv") }
            if (Model.tv) {
                ByPhone()
            } else if (hasCamera(LocalContext.current)) {
                Pill("Scan a code", Modifier.fillMaxWidth().padding(bottom = 24.dp), main = true, icon = Icons.SCAN) { scanning = true }
            }
            Section("Choose your PC", true)
            Words("Tether has to be open on the PC, with \"Allow connections\" on.", size = 15.sp, color = Look.quiet)
            LaunchedEffect(Unit) {
                while (true) {
                    // Waits while nobody sees the page.
                    withFrameNanos {}
                    Core.search()
                    delay(5000)
                }
            }
            if (new.isEmpty()) Entry("Looking for PCs", "On this network", PanelIcons.BUSY) {}
            for (pc in new.sortedBy { it.name }) {
                val tv = Model.kinds[pc.id] == "tv"
                Entry(pc.name, if (tv) "A TV, to use this phone as its remote" else "On this network", if (tv) Icons.TV else Icons.PC) {
                    Pill("Choose", main = new.size == 1, small = true) { target = pc }
                }
            }
            Section("It is not in the list?")
            Words("Type its address. With Tailscale, that is the PC's name or number there.", Modifier.padding(bottom = 12.dp), size = 15.sp, color = Look.quiet)
            val go = { if (address.isNotBlank()) target = Pc(address.trim(), address.trim()) }
            val uri = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Next, autoCorrectEnabled = false)
            Field(address, "Address", options = uri, done = go) { address = it.take(100) }
            Pill("Continue", Modifier.fillMaxWidth().padding(top = 12.dp), enabled = address.isNotBlank(), onClick = go)
        }
        return
    }
    AnyPage(chosen.name, brand, back) {
        val field = remember { FocusRequester() }
        LaunchedEffect(Unit) {
            // Any earlier, and the ring would miss it.
            withFrameNanos {}
            field.requestFocus()
        }
        val where = if (Model.kinds[chosen.id] == "tv") {
            "On the TV, open Tether, Settings, \"Phone as remote\", and type the six digits here."
        } else {
            "On the PC, choose \"Show a code\" next to \"Pairing code\", and type the six digits here."
        }
        Words(where, Modifier.padding(bottom = 18.dp), color = Look.quiet)
        val busy = Model.pairing == Pairing.Busy
        val go = {
            if (code.length == 6 && !busy) {
                Model.pairing = Pairing.Busy
                Core.pair(chosen.id, code)
            }
        }
        if (Model.tv) {
            LaunchedEffect(code) {
                if (code.length == 6) {
                    Board.close()
                    go()
                }
            }
            // The ring stays with the field, whatever came of it.
            LaunchedEffect(Board.open, busy) {
                withFrameNanos {}
                if (!Board.open && !busy) runCatching { field.requestFocus() }
            }
        }
        Field(code, "Six digits", Modifier.focusRequester(field), number, go) { new ->
            code = new.filter(Char::isDigit).take(6)
            if (Model.pairing is Pairing.Failed) Model.pairing = Pairing.Idle
        }
        (Model.pairing as? Pairing.Failed)?.let {
            Words(it.reason, Modifier.padding(top = 14.dp), color = Look.bad)
        }
        Pill(
            if (busy) "Pairing" else "Pair",
            Modifier.fillMaxWidth().padding(top = 20.dp),
            main = true,
            enabled = code.length == 6 && !busy,
            onClick = go,
        )
    }
}

@Composable
fun Slider(name: String, shown: String, value: Float, range: ClosedFloatingPointRange<Float>, change: (Float) -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val span = range.endInclusive - range.start
    Column(Modifier.fillMaxWidth().underline().padding(top = 11.dp, bottom = 3.dp)) {
        Words(name, weight = 600)
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(
                Modifier
                    .weight(1f)
                    .height(46.dp)
                    .semantics {
                        contentDescription = name
                        progressBarRangeInfo = ProgressBarRangeInfo(value, range)
                        setProgress { change(it.coerceIn(range)); true }
                    }
                    .ring(focused)
                    .onKeyEvent {
                        val by = when (it.key) {
                            androidx.compose.ui.input.key.Key.DirectionLeft -> -span / 20
                            androidx.compose.ui.input.key.Key.DirectionRight -> span / 20
                            else -> return@onKeyEvent false
                        }
                        if (it.type == KeyEventType.KeyDown) change((value + by).coerceIn(range))
                        true
                    }
                    .focusable(interactionSource = source)
                    .pointerInput(range) {
                        detectTapGestures { change(range.start + span * (it.x / size.width).coerceIn(0f, 1f)) }
                    }
                    .pointerInput(range) {
                        detectHorizontalDragGestures { point, _ ->
                            change(range.start + span * (point.position.x / size.width).coerceIn(0f, 1f))
                        }
                    }
                    .drawBehind { track((value - range.start) / span) },
            )
            Words(shown, Modifier.widthIn(min = 64.dp), weight = 600, align = TextAlign.End, lines = 1)
        }
    }
}

/** The title of a part of a page. */
@Composable
fun Section(name: String, first: Boolean = false) {
    val spots = LocalSpots.current
    Title(
        name,
        Modifier
            .onGloballyPositioned { spots?.set(name, it.positionInParent().y.roundToInt()) }
            .padding(top = if (first) 0.dp else 28.dp, bottom = 4.dp)
            .semantics { heading() },
        size = 21.sp,
    )
}

@Composable
fun SettingsPage(brand: Brand) {
    val choices = Model.choices
    val jump = listOf("Gamepad", "Trackpad", "Picture and sound", "Safety", "Paired devices", "This phone")
    AnyPage(if (Model.tv) null else "Settings", brand, { Model.screen = Screen.Home }, jump = jump) {
        if (!Model.tv) TouchSettings()
        Section("Picture and sound", Model.tv)
        if (Model.tv) {
            Choice("The PC's screen", listOf(false to "As it is", true to "In this TV's size"), choices.match) { choices.match = it }
        }
        PictureSettings()
        if (!Model.tv) {
            Section("Safety")
            LockSetting()
        }
        Section("Paired devices")
        PairedPcs()
        Section(if (Model.tv) "This TV" else "This phone")
        Words(
            if (Model.tv) "A phone with Tether can be the trackpad, arrows and keyboard of this TV." else "Another device can work on this phone with its mouse and keyboard, if you allow it.",
            Modifier.padding(vertical = 6.dp), size = 14.sp, color = Look.quiet,
        )
        Pill(if (Model.tv) "Phone as remote" else "Let others control it", Modifier.padding(top = 8.dp)) { Model.screen = Screen.Others }
        if (!Model.tv && Model.pcs.isNotEmpty()) {
            Section("Show this screen")
            ShowScreen()
        }
    }
}

@Composable
private fun TouchSettings() {
    val choices = Model.choices
    Section("Gamepad", true)
    Switch("On-screen gamepad", "It also hides by itself while a real controller is connected", choices.showPad) { choices.showPad = it }
    if (choices.showPad) Switch("Joysticks", "Off leaves only the buttons on the screen", choices.sticks) { choices.sticks = it }
    Choice("Buttons", listOf(false to "Around the game", true to "Over the game"), choices.over) { choices.over = it }
    Slider("Size", "${(choices.padSize * 100).toInt()} %", choices.padSize, 0.75f..1.25f) { choices.padSize = it }
    if (choices.over) {
        Slider("See-through", "${100 - (choices.padSolid * 100).toInt()} %", 1 - choices.padSolid, 0.1f..0.9f) { choices.padSolid = 1 - it }
    }
    Switch("Vibration", "The phone buzzes with the buttons and the game", choices.vibrate) { choices.vibrate = it }
    Row(Modifier.padding(top = 14.dp), Arrangement.spacedBy(10.dp)) {
        Pill("Move buttons", Modifier.weight(1f)) { Model.screen = Screen.MoveButtons }
        Pill("Controllers", Modifier.weight(1f)) { Model.screen = Screen.Controller }
    }

    Section("Trackpad")
    Slider("Speed", "${(choices.speed * 100).toInt()} %", choices.speed, 0.4f..2.5f) { choices.speed = it }
}

@Composable
private fun PictureSettings() {
    val choices = Model.choices
    Choice(
        "Most data per second",
        listOf(0 to "Auto", 10 to "10", 20 to "20", 40 to "40", 80 to "80 Mbit"),
        choices.mbps,
        "Auto adapts to the network.",
    ) { choices.mbps = it }
    Choice("Pictures per second", listOf(0 to "As the screen", 60 to "60", 30 to "30"), choices.fps) { choices.fps = it }
    Switch("Sound", "Play the PC's sound here", choices.sound) { choices.sound = it }
    if (!Model.tv) Switch("Clipboard", "Copy here and paste on the PC, or the other way, while its screen is shown", choices.clip) { choices.clip = it }
    Switch("HDR", "When the PC's screen shows HDR and this one can too", choices.hdr) { choices.hdr = it }
    Switch("Measurements", "Show the delay while you play", choices.measure) { choices.measure = it }
    Switch("Last picture", "Keep what was on the PC's screen, on this device only", choices.keepPicture) {
        choices.keepPicture = it
        if (!it) Model.deletePictures()
    }
}

@Composable
private fun LockSetting() {
    val activity = LocalActivity.current ?: return
    if (!Lock.isPossible(activity)) {
        Words("To protect your PCs, first set a screen lock in the phone's settings.", Modifier.padding(vertical = 6.dp), size = 14.sp, color = Look.quiet)
        return
    }
    Switch("App lock", "Asks for your finger, face or code when you open Tether", Model.choices.lock) { on ->
        // Whoever may not open it may not switch this off either.
        Lock.ask(activity, if (on) "Turn on the app lock" else "Turn off the app lock") { Model.choices.lock = on }
    }
}

@Composable
private fun PairedPcs() {
    Words("Away from home, a PC can still be woken if another PC with Tether is awake there and paired with both.", Modifier.padding(vertical = 6.dp), size = 14.sp, color = Look.quiet)
    for (pc in Model.devices) {
        var sure by remember(pc) { mutableStateOf(false) }
        val kind = Model.choices.kind(pc.id)
        val icon = when (kind) {
            "tv" -> Icons.TV
            "phone" -> Icons.PHONE
            else -> Icons.PC
        }
        val state = if (kind == "phone") "A phone" else stateOf(pc)
        Entry(pc.name, if (sure) "It then needs a new code." else state, icon.takeIf { !sure }) {
            if (sure) {
                Pill("Keep", small = true) { sure = false }
                Pill("Really forget", small = true, bad = true) { Model.forget(pc) }
            } else {
                Pill("Forget", small = true) { sure = true }
            }
        }
    }
    Pill(if (Model.tv) "Pair a PC" else "Pair a device", Modifier.padding(top = 14.dp), icon = Icons.ADD) { openPairing() }
}
