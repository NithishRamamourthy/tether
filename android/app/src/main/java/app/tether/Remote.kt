package app.tether

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.os.Build
import android.provider.Settings
import android.view.MotionEvent
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlinx.coroutines.delay

/** Where the fingers move the pointer of a TV, with the place that Android's keyboard types into. */
@SuppressLint("ViewConstructor")
private class RemotePad(context: Context) : FrameLayout(context) {
    val typing = TypingView(context)
    private val out = object : Trackpad.Out {
        override fun move(dx: Int, dy: Int) = Core.moveBy(dx, dy)

        override fun button(button: Int, down: Boolean) {
            // Two fingers go back, as the right button does there.
            Core.button(button, down)
            if (down) typing.startAnew()
        }

        override fun wheel(horizontal: Boolean, delta: Int) = Core.wheel(horizontal, delta)
    }
    private val trackpad = Trackpad(out, resources.displayMetrics.density)

    init {
        addView(typing, ViewGroup.LayoutParams(1, 1))
    }

    @SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        val i = event.actionIndex
        trackpad.speed = Model.choices.speed
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                parent.requestDisallowInterceptTouchEvent(true)
                trackpad.down(event.getPointerId(i), event.getX(i), event.getY(i), event.eventTime)
            }
            MotionEvent.ACTION_MOVE -> for (each in 0 until event.pointerCount) {
                trackpad.move(event.getPointerId(each), event.getX(each), event.getY(each))
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> trackpad.up(event.getPointerId(i), event.eventTime)
            MotionEvent.ACTION_CANCEL -> trackpad.cancel()
        }
        return true
    }
}

/** What is wrong with the TV, or null. */
private fun troubleOf(tv: Pc, state: String?) = when (state) {
    "open" -> null
    "refused" -> "${tv.name} does not let this phone in. On the TV, open Tether, Settings, \"Phone as remote\". It says there what is missing."
    "unpaired" -> "${tv.name} no longer knows this phone. Pair the two again."
    "old" -> "Update Tether on ${tv.name} first."
    "gone" -> "${tv.name} does not answer. Is it on, and on the same network?"
    else -> "Connecting to ${tv.name}"
}

private object Arrows {
    const val UP = "M6 15l6-6 6 6"
    const val DOWN = "M6 9l6 6 6-6"
    const val LEFT = "M15 6l-6 6 6 6"
    const val RIGHT = "M9 6l6 6-6 6"
}

/** The phone as trackpad, arrows and keyboard of a TV. */
@Composable
fun RemotePage(tv: Pc) {
    val back = { Model.screen = Screen.Home }
    var typing by remember { mutableStateOf(false) }
    BackHandler { if (typing) typing = false else back() }
    val context = LocalContext.current
    val pad = remember { RemotePad(context) }
    val state = Model.remote?.takeIf { it.first == tv.id }?.second
    // Not while another app is in front.
    LifecycleStartEffect(tv) {
        Core.remote(tv.id)
        onStopOrDispose {
            Keyboard.letGo()
            pad.typing.hide()
            Core.remote("")
            Model.remote = null
        }
    }
    LaunchedEffect(typing) { if (typing) pad.typing.show() else pad.typing.hide() }
    // The user can also close the keyboard itself, and wants the arrows back then.
    val isOpen = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    var opened by remember { mutableStateOf(false) }
    LaunchedEffect(isOpen) {
        if (!isOpen && opened) typing = false
        opened = isOpen
    }
    Column(
        Modifier.fillMaxSize().background(Look.ground).pointerInput(Unit) {}.statusBarsPadding().navigationBarsPadding().imePadding().padding(16.dp, 8.dp),
        Arrangement.spacedBy(12.dp),
        Alignment.CenterHorizontally,
    ) {
        Row(Modifier.fillMaxWidth(), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            IconButton(Icons.BACK, "Back", onClick = back)
            Title(tv.name, Modifier.weight(1f).semantics { heading() }, 23.sp, 1)
            IconButton(Icons.KEYS, "Keyboard") { typing = !typing }
        }
        Box(
            Modifier.weight(1f).fillMaxWidth().background(Look.soft, RoundedCornerShape(24.dp)).semantics { contentDescription = "Trackpad" },
            Alignment.Center,
        ) {
            AndroidView({ pad }, Modifier.fillMaxSize())
            val words = troubleOf(tv, state) ?: "Move, and tap to press.\nTwo fingers scroll, or tap to go back."
            Words(words, Modifier.padding(28.dp).widthIn(max = 420.dp), size = 15.sp, color = Look.quiet, align = TextAlign.Center)
        }
        if (!typing) {
            @Composable
            fun Way(icon: String, name: String) = IconButton(icon, name, Modifier.size(58.dp)) { Keyboard.press(Keyboard.others.first { it.name == name }) }
            Column(Modifier, Arrangement.spacedBy(6.dp), Alignment.CenterHorizontally) {
                Way(Arrows.UP, "↑")
                Row(Modifier, Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                    Way(Arrows.LEFT, "←")
                    Pill("OK", main = true) { Keyboard.press(Keyboard.ENTER) }
                    Way(Arrows.RIGHT, "→")
                }
                Way(Arrows.DOWN, "↓")
            }
        }
        Row(Modifier.widthIn(max = 480.dp).fillMaxWidth(), Arrangement.spacedBy(10.dp)) {
            Pill("Back", Modifier.weight(1f), icon = Icons.BACK) { Keyboard.press(Keyboard.first[0]) }
            Pill("Home", Modifier.weight(1f), icon = Icons.HOME) { Keyboard.press(Keyboard.held[3]) }
        }
    }
}

/** Six digits for a device that is to control this one, and the ones that may already. */
@Composable
fun OthersPage(brand: Brand) {
    val context = LocalContext.current
    val choices = Model.choices
    val here = if (Model.tv) "this TV" else "this phone"
    var code by remember { mutableStateOf<String?>(null) }
    AnyPage(if (Model.tv) "Phone as remote" else "Control this phone", brand, { Model.screen = Screen.Settings }) {
        // A code works once and for two minutes, so there is always a fresh one.
        LaunchedEffect(Model.joins) {
            while (true) {
                code = Core.showPin()
                delay(115_000)
            }
        }
        DisposableEffect(Unit) {
            Model.open = true
            onDispose {
                Core.hidePin()
                Model.open = false
            }
        }
        if (Hands.running == null) {
            Section("Android has to allow it", true)
            Words("Turn on Tether under Accessibility, so that it may tap and type here for the other device.", Modifier.padding(bottom = 10.dp), size = 15.sp, color = Look.quiet)
            if (Build.VERSION.SDK_INT >= 33) {
                Words("If Android greys it out: open Tether's page in the list of apps, then the menu at the top, and choose \"Allow restricted settings\".", Modifier.padding(bottom = 10.dp), size = 14.sp, color = Look.quiet)
            }
            Pill("Open Accessibility", main = true) {
                runCatching { context.startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) }
                    .onFailure { Model.problem = "Open Android's settings, and there Accessibility." }
            }
        }
        Section("Pair a device", Hands.running != null)
        Words("Open Tether on the other device, choose to pair one, then $here, and type:", size = 15.sp, color = Look.quiet)
        Title(code?.chunked(3)?.joinToString(" ") ?: "", Modifier.padding(vertical = 14.dp), if (Model.tv) 54.sp else 44.sp, 1)
        remember(code) { code?.let(Core::offer) }?.let {
            Words("Or scan this in Tether on a phone:", Modifier.padding(bottom = 10.dp), size = 15.sp, color = Look.quiet)
            Code(it, "The same code for a camera", 200.dp)
        }
        if (Model.devices.isEmpty()) return@AnyPage
        Section("Who may control $here")
        for (other in Model.devices) {
            Switch(other.name, "With its mouse and keyboard, or as a remote", other.id in choices.control) { choices.letControl(other.id, it) }
        }
    }
}
