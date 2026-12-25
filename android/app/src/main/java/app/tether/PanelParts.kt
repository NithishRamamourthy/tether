package app.tether

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitHorizontalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.horizontalDrag
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.LineHeightStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlin.math.roundToInt

/** The drawings of the panel. Those of the shortcuts have the names that `config.rs` gives them. */
object PanelIcons {
    const val PLAY = "M8 5.5v13l11-6.5Z"
    const val PAUSE = "M8 5v14M16 5v14"
    const val NEXT = "M6 6v12l9-6ZM18 6v12"
    const val PREVIOUS = "M18 6v12l-9-6ZM6 6v12"
    const val MIC = "M12 3a3 3 0 0 1 3 3v5a3 3 0 0 1-6 0V6a3 3 0 0 1 3-3ZM6 11a6 6 0 0 0 12 0M12 17v4"
    const val MIC_OFF = "$MIC M4 3l16 18"
    const val EAR = "M4 15v-3a8 8 0 0 1 16 0v3M4 14h3v6H4ZM17 14h3v6h-3Z"
    const val EAR_OFF = "$EAR M4 3l16 18"
    const val LEAVE = "M9 4H4v16h5M13 8l5 4-5 4M18 12H9"
    const val GRID = "M4 4h6v6H4ZM14 4h6v6h-6ZM4 14h6v6H4ZM14 14h6v6h-6Z"
    const val CLOSE = "M6 6l12 12M18 6L6 18"
    const val SIZE = "M9 19h10V9M19 19L6 6"
    const val SUN = "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8ZM12 3v2M12 19v2M3 12h2M19 12h2" +
        "M5.6 5.6L7 7M17 17l1.4 1.4M5.6 18.4L7 17M17 7l1.4-1.4"
    const val MOON = "M19 14.5A8 8 0 1 1 9.5 5a6.5 6.5 0 0 0 9.5 9.5Z"
    private const val HIGH = "M7 15a4 4 0 1 1 1-7.9 5 5 0 0 1 9.5 1.5A3.3 3.3 0 0 1 17 15Z"
    const val CLOUD = "M7 18a4 4 0 1 1 1-7.9 5 5 0 0 1 9.5 1.5A3.3 3.3 0 0 1 17 18Z"
    const val RAIN = "$HIGH M8 18l-1 2M12 18l-1 2M16 18l-1 2"
    const val SNOW = "$HIGH M8 18.5h.01M12 18.5h.01M16 18.5h.01M10 21h.01M14 21h.01"
    const val FOG = "M5 9h14M3 13h14M7 17h14"
    const val STORM = "$HIGH M12.5 14l-2.5 4h4l-2.5 4"
    const val BUSY = "M12 3a9 9 0 1 0 9 9"
    const val WAIT = "M12 4v10M12 19h.01"
    const val DONE = "M5 12l5 5 9-10"

    private const val STAR = "M12 3l2.7 6 6.3.6-4.8 4.2 1.5 6.4L12 16.8 6.3 20.2l1.5-6.4L3 9.6 9.3 9Z"
    private val shortcuts = mapOf(
        "star" to STAR,
        "code" to "M8 7l-5 5 5 5M16 7l5 5-5 5M14 4l-4 16",
        "web" to "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM3 12h18M12 3c5 5 5 13 0 18M12 3c-5 5-5 13 0 18",
        "folder" to "M3 6h6l2 2h10v11H3Z",
        "shot" to "M4 8V4h4M16 4h4v4M20 16v4h-4M8 20H4v-4M9 9h6v6H9Z",
        "cup" to "M5 8h11v6a5 5 0 0 1-5 5h-1a5 5 0 0 1-5-5ZM16 9h2a2.5 2.5 0 0 1 0 5h-2M8 3v2M12 3v2",
        "mic" to MIC,
        "play" to PLAY,
        "game" to Icons.PAD,
        "mail" to "M3 6h18v13H3ZM3 7l9 7 9-7",
        "file" to "M6 3h8l5 5v13H6ZM14 3v5h5M9 13h7M9 17h7",
        "gear" to Icons.GEAR,
    )

    /** A newer PC may have drawings that we do not. */
    fun ofShortcut(name: String) = shortcuts[name] ?: STAR

    fun ofWeather(code: Int, day: Boolean) = when (code) {
        0, 1 -> if (day) SUN else MOON
        45, 48 -> FOG
        in 51..67, in 80..82 -> RAIN
        in 71..77, 85, 86 -> SNOW
        in 95..99 -> STORM
        else -> CLOUD
    }
}

/** While a finger is on something that has its own use for being held, that does not arrange widgets. */
object Held {
    var elsewhere = false
}

private val plum = listOf(Color(0xff6a4a66), Color(0xff503650))
private val peach = listOf(Color(0xffffc4b0), Color(0xffff9f86))

/** The raised shape of the design: an edge below, a light rim above. [on] is pressed in and light. */
@Composable
private fun Modifier.raised(round: Dp, main: Boolean, pressed: Boolean, on: Boolean): Modifier {
    val down by animateFloatAsState(if (pressed || on) 1f else 0f, tween(80), label = "press")
    val edge = if (main) Color(0xffa8485c) else Color(0xff1c0f1e)
    val rim = if (main) Color(0xffffe6da) else Color(0xffa07c98)
    val shape = RoundedCornerShape(round)
    fun DrawScope.corner() = CornerRadius(minOf(round.toPx(), size.minDimension / 2))
    return drawBehind { drawRoundRect(edge, Offset(0f, 3.5.dp.toPx()), size, corner()) }
        .offset { IntOffset(0, (2.5.dp.toPx() * down).roundToInt()) }
        .then(
            if (on) {
                Modifier.background(Look.text, shape)
            } else {
                Modifier.background(Brush.verticalGradient(if (main) peach else plum), shape)
            },
        )
        .drawBehind {
            if (on) return@drawBehind
            val line = 1.dp.toPx()
            val fade = Brush.verticalGradient(listOf(rim, Color.Transparent), 0f, size.height * 0.4f)
            drawRoundRect(fade, Offset(line / 2, line / 2), Size(size.width - line, size.height), corner(), style = Stroke(line))
        }
        .clip(shape)
}

/** A button with words. [on] is for those that stay in, such as mute. */
@Composable
fun Pill(
    text: String,
    modifier: Modifier = Modifier,
    main: Boolean = false,
    on: Boolean? = null,
    enabled: Boolean = true,
    icon: String? = null,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    Row(
        modifier
            .alpha(if (enabled) 1f else 0.45f)
            .raised(24.dp, main, pressed, on == true)
            .clickable(source, null, enabled, role = Role.Button, onClick = onClick)
            .semantics { if (on != null) stateDescription = if (on) "On" else "Off" }
            .defaultMinSize(minWidth = 56.dp, minHeight = 48.dp)
            .padding(horizontal = 20.dp, vertical = 10.dp),
        Arrangement.Center,
        Alignment.CenterVertically,
    ) {
        val color = if (main || on == true) Look.onAccent else Look.text
        if (icon != null) {
            Icon(icon, 22.dp, color)
            Box(Modifier.size(9.dp))
        }
        Words(text, size = 15.sp, color = color, weight = if (main) 600 else 500, lines = 1)
    }
}

@Composable
fun RoundButton(icon: String, name: String, main: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    Box(
        Modifier
            .alpha(if (enabled) 1f else 0.4f)
            .raised(40.dp, main, pressed, false)
            .clickable(source, null, enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = name }
            .size(if (main) 66.dp else 54.dp),
        Alignment.Center,
    ) { Icon(icon, if (main) 30.dp else 24.dp, if (main) Look.onAccent else Look.text, 1.8f) }
}

/** A large key with a drawing and a name. */
@Composable
fun BigKey(
    icon: String,
    name: String,
    modifier: Modifier = Modifier,
    on: Boolean? = null,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val color = if (on == true) Look.onAccent else Look.text
    Column(
        modifier
            .alpha(if (enabled) 1f else 0.45f)
            .raised(20.dp, false, pressed, on == true)
            .clickable(source, null, enabled, role = Role.Button, onClick = onClick)
            .semantics { if (on != null) stateDescription = if (on) "On" else "Off" }
            .padding(6.dp),
        Arrangement.spacedBy(5.dp, Alignment.CenterVertically),
        Alignment.CenterHorizontally,
    ) {
        Icon(icon, 34.dp, color, 1.8f)
        Words(name, size = 14.sp, color = color, weight = 500, lines = 1)
    }
}

private const val HOLD = 1200L

/** Works only after it was held for a while, because what it does cannot be taken back. */
@Composable
fun HoldButton(text: String, onHeld: () -> Unit) {
    var held by remember { mutableStateOf(false) }
    val feel = LocalHapticFeedback.current
    val now by rememberUpdatedState(onHeld)
    val filled by animateFloatAsState(
        if (held) 1f else 0f,
        if (held) tween(HOLD.toInt(), easing = LinearEasing) else snap(),
        label = "hold",
    )
    LaunchedEffect(held) {
        if (!held) return@LaunchedEffect
        // Not the end of the animation, because the user may have animations off.
        delay(HOLD)
        feel.performHapticFeedback(HapticFeedbackType.LongPress)
        now()
        held = false
    }
    Box(
        Modifier
            .raised(24.dp, main = false, pressed = held, on = false)
            .drawBehind { drawRect(Look.accent.copy(alpha = 0.4f), size = Size(size.width * filled, size.height)) }
            .pointerInput(Unit) {
                awaitEachGesture {
                    awaitFirstDown()
                    Held.elsewhere = true
                    held = true
                    try {
                        waitForUpOrCancellation()
                    } finally {
                        held = false
                        Held.elsewhere = false
                    }
                }
            }
            .clearAndSetSemantics {
                contentDescription = text
                role = Role.Button
                // A screen reader has no way to hold, and makes touching by accident unlikely.
                onClick(text) { now(); true }
            }
            .defaultMinSize(minHeight = 48.dp)
            .padding(horizontal = 20.dp, vertical = 10.dp),
        Alignment.Center,
    ) { Words(text, size = 15.sp, weight = 500, lines = 1) }
}

/**
 * A slider from 0 to [most]. While a finger is on it, and a moment longer, it stays where the finger
 * put it, whatever the PC says. [moving] is told every step and [end] only the last one.
 */
@Composable
fun Level(
    name: String,
    value: Float,
    most: Float,
    modifier: Modifier = Modifier,
    small: Boolean = false,
    enabled: Boolean = true,
    say: String,
    moving: (Float) -> Unit = {},
    end: (Float) -> Unit = {},
) {
    var own by remember { mutableStateOf<Float?>(null) }
    var down by remember { mutableStateOf(false) }
    LaunchedEffect(own, down) {
        if (own == null || down) return@LaunchedEffect
        // Until then the PC has answered with where it really is.
        delay(1500)
        own = null
    }
    val move by rememberUpdatedState(moving)
    val finish by rememberUpdatedState(end)
    val range by rememberUpdatedState(most)
    val shown = (own ?: value).coerceIn(0f, most)
    val gesture = if (!enabled) Modifier else Modifier.pointerInput(Unit) {
        val edge = (if (small) 7.dp else 12.dp).toPx()
        fun set(x: Float) = (((x - edge) / (size.width - 2 * edge)).coerceIn(0f, 1f) * range).also {
            own = it
            move(it)
        }
        awaitEachGesture {
            val first = awaitFirstDown()
            Held.elsewhere = true
            try {
                // A finger that goes up or down wants to scroll.
                val start = awaitHorizontalTouchSlopOrCancellation(first.id) { change, _ -> change.consume() }
                if (start == null) {
                    val event = currentEvent.changes.first()
                    if (!event.isConsumed && !event.pressed) finish(set(event.position.x))
                    return@awaitEachGesture
                }
                down = true
                var last = set(start.position.x)
                horizontalDrag(start.id) {
                    it.consume()
                    last = set(it.position.x)
                }
                finish(last)
            } finally {
                down = false
                Held.elsewhere = false
            }
        }
    }
    Box(
        modifier
            .height(48.dp)
            .alpha(if (enabled) 1f else 0.6f)
            .clearAndSetSemantics {
                contentDescription = name
                stateDescription = say
                progressBarRangeInfo = ProgressBarRangeInfo(shown, 0f..most)
                if (enabled) {
                    setProgress {
                        val to = it.coerceIn(0f, most)
                        own = to
                        move(to)
                        finish(to)
                        true
                    }
                }
            }
            .then(gesture)
            .drawBehind {
                val line = (if (small) 4.dp else 7.dp).toPx()
                val radius = (if (small) 7.dp else 12.dp).toPx()
                val at = radius + (size.width - 2 * radius) * (shown / most)
                val top = (size.height - line) / 2
                val round = CornerRadius(line)
                drawRoundRect(Color(0x38ffffff), Offset(0f, top), Size(size.width, line), round)
                drawRoundRect(Look.accent, Offset(0f, top), Size(at, line), round)
                if (enabled) thumb(Offset(at, size.height / 2), radius, small)
            },
    )
}

private fun DrawScope.thumb(at: Offset, radius: Float, small: Boolean) {
    drawCircle(Color(0x50000000), radius, at + Offset(0f, radius / 5))
    drawCircle(Color(0xffffc0ab), radius, at)
    if (!small) {
        drawCircle(Color(0xffe98474), radius * 0.95f, at, style = Stroke(radius * 0.1f))
        drawCircle(Color(0xfff79c86), radius * 0.66f, at)
    }
}

/** How full something is. The words beside it say it as well. */
@Composable
fun Meter(percent: Int, modifier: Modifier = Modifier) = Box(
    modifier.fillMaxWidth().height(10.dp).clip(RoundedCornerShape(5.dp)).drawBehind {
        drawRect(Color(0x2effffff))
        drawRoundRect(Look.accent, size = Size(size.width * percent / 100, size.height), cornerRadius = CornerRadius(size.height / 2))
    },
)

/** Large words in the title's type, as large as there is room for. */
@Composable
fun Big(text: String, size: TextUnit, modifier: Modifier = Modifier) = BasicText(
    text,
    modifier,
    TextStyle(
        Look.text, size, fontFamily = Look.title, lineHeight = 1.05.em, letterSpacing = (-0.01).em,
        lineHeightStyle = LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None),
        fontFeatureSettings = "tnum",
    ),
    overflow = TextOverflow.Ellipsis,
    maxLines = 1,
    autoSize = TextAutoSize.StepBased(20.sp, size, 1.sp),
)

/** One line about why a widget is empty. */
@Composable
fun Reason(text: String, modifier: Modifier = Modifier) = Words(text, modifier, size = 15.sp, color = Look.quiet)

/** What a widget shows of its topic, or why it shows nothing. */
@Composable
fun <T> Shown(told: Told<T>, name: String, nothing: String, content: @Composable (T) -> Unit) = when (told) {
    Told.Waiting -> Unit
    Told.Nothing -> Reason(nothing)
    Told.Off -> Reason("$name: not allowed yet. Allow it in Tether on the PC, on the page Panel.")
    is Told.Here -> content(told.value)
}

/** Shades what lies at the right edge, where more is hidden. */
fun Modifier.fadeEnd() = graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }.drawWithContent {
    drawContent()
    val fade = Brush.horizontalGradient(0f to Color.Black, 0.9f to Color.Black, 1f to Color.Transparent)
    drawRect(fade, blendMode = BlendMode.DstIn)
}
