package app.tether

import android.animation.ValueAnimator
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.ExperimentalTextApi
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontVariation
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlin.math.min
import kotlinx.coroutines.delay

/** One set of colours. The [sky] goes from its top down to the nearest hill, and so does the [wall]. */
class Colours(
    val ground: Color,
    val text: Color,
    val quiet: Color,
    val soft: Color,
    val line: Color,
    val accent: Color,
    val onAccent: Color,
    val bad: Color,
    val bezel: Color,
    val metal: Color,
    val sun: Color,
    val onSky: Color,
    val sky: List<Color>,
    val wall: List<Color>,
)

private fun colours(vararg all: Long) = all.map(::Color)

private val light = Colours(
    ground = Color(0xfff8ece6), text = Color(0xff33202f), quiet = Color(0xff715366), soft = Color(0xffecd8d0),
    line = Color(0xffead5cc), accent = Color(0xffb0375a), onAccent = Color.White, bad = Color(0xffa3261f),
    bezel = Color(0xff2e1d2b), metal = Color(0xff4d3447), sun = Color(0xfffff3df), onSky = Color(0xff33202f),
    sky = colours(0xfffbcdb6, 0xffee9d96, 0xffcd6c86, 0xff94467a, 0xff5a2a5c),
    wall = colours(0xfff59b8b, 0xffd9738a, 0xffa94c78, 0xff6d2f63, 0xff3f1d47),
)
private val dark = Colours(
    ground = Color(0xff2a1c2b), text = Color(0xfffbeee8), quiet = Color(0xffc9adbd), soft = Color(0xff443145),
    line = Color(0xff40303f), accent = Color(0xffffb199), onAccent = Color(0xff3a1420), bad = Color(0xffff9d92),
    bezel = Color(0xff0f0910), metal = Color(0xff0f0910), sun = Color(0xffffd9a8), onSky = Color(0xfffbeee8),
    sky = colours(0xff54305c, 0xff7d3a67, 0xff5b2857, 0xff3e1c46, 0xff260f31),
    wall = colours(0xff8a4a70, 0xffa14478, 0xff6b2d63, 0xff45204f, 0xff260f31),
)

/** The colours and shapes of `DESIGN.md`. */
object Look {
    /** Follows Android. TVs stay dark, since they are watched in the evening. */
    var isDark by mutableStateOf(true)
    private val now get() = if (isDark) dark else light

    val ground get() = now.ground
    val text get() = now.text
    val quiet get() = now.quiet
    val soft get() = now.soft
    val line get() = now.line
    val accent get() = now.accent
    val onAccent get() = now.onAccent
    val bad get() = now.bad
    val bezel get() = now.bezel
    val metal get() = now.metal
    val sun get() = now.sun
    val sky get() = now.sky
    val wall get() = now.wall

    /** Words on the sky, and on the dark hills further down. */
    val onSky get() = if (Sky.scene.asleep) onHill else now.onSky
    val onHill = Color(0xfffbeee8)

    /** The sky while the PC sleeps is the same in both. */
    val night = colours(0xff241a38, 0xff2f2046, 0xff271a3b, 0xff1d132e, 0xff140d21)
    val corner = RoundedCornerShape(18.dp)
    val card = RoundedCornerShape(26.dp)
    val dock = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp)

    @OptIn(ExperimentalTextApi::class)
    val plain = FontFamily(
        listOf(400, 500, 600).map {
            Font(
                R.font.figtree,
                FontWeight(it),
                variationSettings = FontVariation.Settings(FontVariation.weight(it)),
            )
        },
    )

    @OptIn(ExperimentalTextApi::class)
    val title = FontFamily(
        Font(
            R.font.literata,
            variationSettings = FontVariation.Settings(
                FontVariation.weight(400),
                FontVariation.Setting("opsz", 36f),
            ),
        ),
    )
}

/** Line drawings on a field of 24 by 24. */
object Icons {
    const val PAD = "M7 8h10a4 4 0 0 1 4 4l.6 4a2.2 2.2 0 0 1-4 1.4L15.5 15h-7l-2.1 2.4" +
        "a2.2 2.2 0 0 1-4-1.4L3 12a4 4 0 0 1 4-4ZM8 10.5v3M6.5 12h3M15.5 11h.01M17.5 13h.01"
    const val KEYS = "M3 7h18v10H3ZM6.5 10h.01M10 10h.01M13.5 10h.01M17 10h.01M8 14h8"
    const val MENU = "M5 8h14M5 12h14M5 16h14"
    const val VIEW = "M4 7h10v8H4ZM10 15v3h10v-8h-6"
    const val BACK = "M14 6l-6 6 6 6"
    const val MORE = "M6 12h.01M12 12h.01M18 12h.01"
    const val PC = "M3 4h18v12.5H3ZM12 16.5v3.5M7 20h10"
    const val TV = "M3 5h18v12H3ZM8 20h8"
    const val PHONE = "M8.5 3h7A1.5 1.5 0 0 1 17 4.5v15a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 7 19.5v-15A1.5 1.5 0 0 1 8.5 3ZM11 18h2"
    const val HOME = "M4 11.5 12 5l8 6.5M6.5 10v9h11v-9"
    const val SCAN = "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5M8 8h3v3H8ZM13 13h3v3h-3ZM14.5 8.5h.01M8.5 15.5h.01"
    const val ADD = "M12 5v14M5 12h14"
    const val TRACKPAD = "M8 4h8a2.5 2.5 0 0 1 2.5 2.5v11A2.5 2.5 0 0 1 16 20H8a2.5 2.5 0 0 1-2.5-2.5v-11A2.5 2.5 0 0 1 8 4ZM5.5 14h13M12 14v6"
    const val GEAR = "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6ZM12 3v3M12 18v3M3 12h3M18 12h3" +
        "M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1"
}

/** The colour of words and drawings where that is not the usual one, as on the sky. */
val LocalInk = compositionLocalOf<Color?> { null }

@Composable
fun InInk(color: Color, content: @Composable () -> Unit) = CompositionLocalProvider(LocalInk provides color, content = content)

@Composable
fun Words(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 16.sp,
    color: Color = LocalInk.current ?: Look.text,
    weight: Int = 400,
    align: TextAlign = TextAlign.Start,
    lines: Int = Int.MAX_VALUE,
) = BasicText(
    text,
    modifier,
    TextStyle(
        color = color,
        fontSize = size,
        fontFamily = Look.plain,
        fontWeight = FontWeight(weight),
        textAlign = align,
        lineHeight = 1.4.em,
    ),
    maxLines = lines,
    overflow = TextOverflow.Ellipsis,
)

@Composable
fun Title(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 34.sp,
    lines: Int = 2,
    align: TextAlign = TextAlign.Start,
    color: Color = LocalInk.current ?: Look.text,
) =
    BasicText(
        text,
        modifier,
        TextStyle(color, size, textAlign = align, fontFamily = Look.title, lineHeight = 1.08.em),
        maxLines = lines,
        overflow = TextOverflow.Ellipsis,
    )

@Composable
fun Icon(path: String, size: Dp, color: Color = LocalInk.current ?: Look.text, width: Float = 1.7f) {
    val shape = remember(path) { PathParser().parsePathString(path).toPath() }
    Canvas(Modifier.size(size)) {
        scale(this.size.width / 24, Offset.Zero) {
            drawPath(shape, color, style = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/**
 * Turns while something is going on. With [calm], or without animations, it takes a step each second:
 * a sign that stands still looks stuck.
 */
@Composable
fun Busy(size: Dp, color: Color = LocalInk.current ?: Look.text, width: Float = 1.7f, calm: Boolean = !ValueAnimator.areAnimatorsEnabled()) {
    var turn by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(calm) {
        while (true) {
            if (calm) delay(1000)
            // Waits while nobody sees it.
            withFrameNanos { now -> turn = if (calm) turn + 90 else now / 1_000_000 % 1200 * 0.3f }
        }
    }
    Box(Modifier.graphicsLayer { rotationZ = turn }) { Icon(PanelIcons.BUSY, size, color, width) }
}

/** A ring with some space around the thing, so that a controller's user sees where they are. */
fun Modifier.ring(focused: Boolean, round: Dp = 18.dp) = if (!focused) this else drawBehind {
    val out = 4.5.dp.toPx()
    val corner = minOf(round.toPx(), size.minDimension / 2) + out
    drawRoundRect(
        Look.text, Offset(-out, -out), Size(size.width + 2 * out, size.height + 2 * out),
        CornerRadius(corner), style = Stroke(3.dp.toPx()),
    )
}

/**
 * A button with words. One per screen is [main]. [on] is for those that stay in, such as mute, and
 * [bad] for what one could regret.
 */
@Composable
fun Pill(
    text: String,
    modifier: Modifier = Modifier,
    main: Boolean = false,
    on: Boolean? = null,
    enabled: Boolean = true,
    icon: String? = null,
    small: Boolean = false,
    bad: Boolean = false,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val focused by source.collectIsFocusedAsState()
    val lit = main || on == true
    val color = if (lit) Look.onAccent else if (bad) Look.bad else Look.text
    Row(
        modifier
            .alpha(if (enabled) 1f else 0.45f)
            .ring(focused, 40.dp)
            .background(if (lit) Look.accent else Look.soft, RoundedCornerShape(50))
            .clip(RoundedCornerShape(50))
            .background(if (pressed) color.copy(alpha = 0.14f) else Color.Transparent)
            .clickable(source, null, enabled, role = Role.Button, onClick = onClick)
            .semantics { if (on != null) stateDescription = if (on) "On" else "Off" }
            .defaultMinSize(minWidth = 56.dp, minHeight = if (small) 46.dp else if (main) 54.dp else 50.dp)
            .padding(horizontal = if (small) 16.dp else 18.dp, vertical = 6.dp),
        Arrangement.Center,
        Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon, 22.dp, color)
            Spacer(Modifier.width(9.dp))
        }
        Words(text, size = if (small) 15.sp else if (main) 17.sp else 16.sp, color = color, weight = if (lit) 600 else 500, lines = 1)
    }
}

/** A round button. Without a [ground] of its own it is one that lies on the landscape. */
@Composable
fun IconButton(
    icon: String,
    name: String,
    modifier: Modifier = Modifier.size(48.dp),
    on: Boolean = false,
    ground: Color = Look.ground,
    size: Dp = 24.dp,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val shape = RoundedCornerShape(50)
    Box(
        modifier
            .ring(focused, 40.dp)
            .background(if (on) Look.accent else ground, shape)
            .clip(shape)
            .clickable(source, null, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = name },
        Alignment.Center,
    ) { Icon(icon, size, if (on) Look.onAccent else Look.text) }
}

/** The thin line below one row of a list. */
fun Modifier.underline() = drawBehind {
    val line = 1.dp.toPx()
    drawRect(Look.line, Offset(0f, size.height - line), Size(size.width, line))
}

/** One row of a list: what it is, more about it, and what can be done. */
@Composable
fun Entry(name: String, about: String = "", icon: String? = null, modifier: Modifier = Modifier, end: @Composable RowScope.() -> Unit) = Row(
    modifier.fillMaxWidth().underline().heightIn(min = 62.dp).padding(vertical = 9.dp),
    Arrangement.spacedBy(10.dp),
    Alignment.CenterVertically,
) {
    if (icon == PanelIcons.BUSY) Busy(24.dp) else if (icon != null) Icon(icon, 24.dp)
    Column(Modifier.weight(1f)) {
        Words(name, weight = 600, lines = 2)
        if (about.isNotEmpty()) Words(about, size = 14.sp, color = Look.quiet)
    }
    end()
}

@Composable
fun Switch(name: String, explanation: String, on: Boolean, change: (Boolean) -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val at by animateFloatAsState(if (on) 1f else 0f, tween(150), label = "switch")
    Entry(name, explanation, modifier = Modifier.ring(focused).toggleable(on, source, null, role = Role.Switch, onValueChange = change)) {
        // The knob's place says it as well as the colour.
        Canvas(Modifier.size(50.dp, 30.dp)) {
            drawRoundRect(if (on) Look.accent else Look.soft, cornerRadius = CornerRadius(size.height / 2))
            val x = size.height / 2 + (size.width - size.height) * at
            drawCircle(if (on) Look.onAccent else Look.quiet, 11.dp.toPx(), Offset(x, size.height / 2))
        }
    }
}

/** A few choices side by side, on [ground]. The chosen one lies on [lit]. */
@Composable
fun <T> Pills(
    options: List<Pair<T, String>>,
    chosen: T,
    modifier: Modifier = Modifier,
    ground: Color = Look.soft,
    lit: Color = Look.ground,
    role: Role = Role.RadioButton,
    choose: (T) -> Unit,
) = Row(modifier.background(ground, RoundedCornerShape(50)).padding(4.dp), Arrangement.spacedBy(2.dp)) {
    for ((value, label) in options) {
        val source = remember { MutableInteractionSource() }
        val focused by source.collectIsFocusedAsState()
        val on = value == chosen
        Box(
            Modifier
                .weight(1f, fill = role == Role.RadioButton)
                .ring(focused, 40.dp)
                .background(if (on) lit else Color.Transparent, RoundedCornerShape(50))
                .selectable(on, source, null, role = role) { choose(value) }
                .heightIn(min = 44.dp)
                .padding(horizontal = if (role == Role.RadioButton) 6.dp else 20.dp),
            Alignment.Center,
        ) {
            Words(label, size = 15.sp, color = if (on) Look.text else Look.quiet, weight = if (on) 600 else 400, lines = 1)
        }
    }
}

/** One of a few choices. */
@Composable
fun <T> Choice(name: String, options: List<Pair<T, String>>, chosen: T, about: String = "", choose: (T) -> Unit) {
    Column(Modifier.fillMaxWidth().underline().padding(vertical = 11.dp)) {
        Words(name, weight = 600)
        if (about.isNotEmpty()) Words(about, size = 14.sp, color = Look.quiet)
        Pills(options, chosen, Modifier.fillMaxWidth().padding(top = 8.dp), choose = choose)
    }
}

/** The line and the knob of a slider that is [full] up to there. */
fun DrawScope.track(full: Float, small: Boolean = false, knob: Boolean = true) {
    val line = (if (small) 6.dp else 8.dp).toPx()
    val radius = (if (small) 8.dp else 12.dp).toPx()
    val at = radius + (size.width - 2 * radius) * full.coerceIn(0f, 1f)
    val top = (size.height - line) / 2
    val round = CornerRadius(line)
    drawRoundRect(Look.soft, Offset(0f, top), Size(size.width, line), round)
    drawRoundRect(Look.accent, Offset(0f, top), Size(at, line), round)
    if (knob) drawCircle(Look.accent, radius, Offset(at, size.height / 2))
}
