package app.tether

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsFocusedAsState
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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

/** The colours and shapes of `DESIGN.md`. */
object Look {
    val ground = Color(0xff2a1c2b)
    val deep = Color(0xff1e131f)
    val text = Color(0xfffff4ee)
    val quiet = Color(0xffdcc3cf)
    val soft = Color(0xff4b3449)
    val accent = Color(0xffffb199)
    val onAccent = Color(0xff3a1420)
    val corner = RoundedCornerShape(14.dp)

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
    const val GEAR = "M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6ZM12 3v3M12 18v3M3 12h3M18 12h3" +
        "M5.6 5.6l2.1 2.1M16.3 16.3l2.1 2.1M5.6 18.4l2.1-2.1M16.3 7.7l2.1-2.1"
}

@Composable
fun Words(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 16.sp,
    color: Color = Look.text,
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
fun Title(text: String, modifier: Modifier = Modifier, size: TextUnit = 34.sp, lines: Int = 2) =
    BasicText(
        text,
        modifier,
        TextStyle(Look.text, size, fontFamily = Look.title, lineHeight = 1.08.em),
        maxLines = lines,
        overflow = TextOverflow.Ellipsis,
    )

@Composable
fun Icon(path: String, size: Dp, color: Color = Look.text, width: Float = 1.7f) {
    val shape = remember(path) { PathParser().parsePathString(path).toPath() }
    Canvas(Modifier.size(size)) {
        scale(this.size.width / 24, Offset.Zero) {
            drawPath(shape, color, style = Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/** A white ring, so that a controller's user sees where they are. */
fun Modifier.ring(focused: Boolean, shape: Shape = Look.corner) =
    if (focused) border(3.dp, Look.text, shape) else this

/** A raised button that sinks when it is pressed. One per screen is [main]. */
@Composable
fun Raised(
    text: String,
    modifier: Modifier = Modifier,
    main: Boolean = false,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val focused by source.collectIsFocusedAsState()
    val colors = if (main) {
        listOf(Color(0xffffc4b0), Color(0xffff9f86))
    } else {
        listOf(Color(0xff6a4a66), Color(0xff503650))
    }
    val edge = if (main) Color(0xffa8485c) else Color(0xff1c0f1e)
    val rim = if (main) Color(0xffffe6da) else Color(0xffa07c98)
    Box(
        modifier
            .alpha(if (enabled) 1f else 0.45f)
            .drawBehind {
                val round = CornerRadius(14.dp.toPx())
                drawRoundRect(edge, Offset(0f, 4.dp.toPx()), size, round)
            }
            .offset(y = if (pressed) 3.dp else 0.dp)
            .background(Brush.verticalGradient(colors), Look.corner)
            .drawBehind {
                val line = 1.dp.toPx()
                val round = CornerRadius(14.dp.toPx())
                val fade = Brush.verticalGradient(listOf(rim, Color.Transparent), 0f, size.height / 2)
                drawRoundRect(fade, Offset(line, line), Size(size.width - 2 * line, size.height), round, style = Stroke(1.5f * line))
            }
            .ring(focused)
            .clickable(source, null, enabled, role = Role.Button, onClick = onClick)
            .padding(PaddingValues(18.dp, 15.dp)),
        Alignment.Center,
    ) {
        Words(text, size = 17.sp, color = if (main) Look.onAccent else Look.text, weight = if (main) 600 else 500, lines = 1)
    }
}

@Composable
fun IconButton(
    icon: String,
    name: String,
    modifier: Modifier = Modifier,
    on: Boolean = false,
    ground: Color = Color.Transparent,
    size: Dp = 26.dp,
    onClick: () -> Unit,
) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    val shape = RoundedCornerShape(50)
    Box(
        modifier
            .background(if (on) Look.accent else ground, shape)
            .ring(focused, shape)
            .clickable(source, null, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = name },
        Alignment.Center,
    ) { Icon(icon, size, if (on) Look.onAccent else Look.text) }
}

@Composable
fun Switch(name: String, explanation: String, on: Boolean, change: (Boolean) -> Unit) {
    val source = remember { MutableInteractionSource() }
    val focused by source.collectIsFocusedAsState()
    Row(
        Modifier
            .fillMaxWidth()
            .ring(focused)
            .clickable(source, null, role = Role.Switch) { change(!on) }
            .padding(vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 16.dp)) {
            Words(name, weight = 600)
            if (explanation.isNotEmpty()) Words(explanation, size = 14.sp, color = Look.quiet)
        }
        // The knob's place says it as well as the colour.
        Canvas(Modifier.size(46.dp, 27.dp)) {
            val round = CornerRadius(size.height / 2)
            drawRoundRect(if (on) Look.accent else Look.soft, cornerRadius = round)
            val x = if (on) size.width - size.height / 2 else size.height / 2
            drawCircle(if (on) Look.onAccent else Look.quiet, size.height * 0.37f, Offset(x, size.height / 2))
        }
    }
}

/** One of a few choices. */
@Composable
fun <T> Choice(name: String, options: List<Pair<T, String>>, chosen: T, choose: (T) -> Unit) {
    Column(Modifier.padding(vertical = 10.dp)) {
        Words(name, weight = 600)
        Row(
            Modifier
                .padding(top = 8.dp)
                .fillMaxWidth()
                .background(Look.deep, Look.corner)
                .padding(4.dp),
        ) {
            for ((value, label) in options) {
                val source = remember { MutableInteractionSource() }
                val focused by source.collectIsFocusedAsState()
                val on = value == chosen
                Box(
                    Modifier
                        .weight(1f)
                        .background(if (on) Look.accent else Color.Transparent, RoundedCornerShape(11.dp))
                        .ring(focused, RoundedCornerShape(11.dp))
                        .clickable(source, null, role = Role.RadioButton) { choose(value) }
                        .semantics { if (on) contentDescription = "$label, chosen" }
                        .padding(vertical = 11.dp),
                    Alignment.Center,
                ) {
                    Words(label, size = 14.sp, color = if (on) Look.onAccent else Look.text, weight = if (on) 600 else 400, lines = 1)
                }
            }
        }
    }
}

/** Tether's evening. [shift] moves the sun to the left, in 1600ths of the picture's width. */
@Composable
fun Wallpaper(modifier: Modifier = Modifier, shift: Float = 0f, shade: Float = 0.5f) {
    val hills = remember {
        listOf(
            "M0 420C160 330 300 360 460 440S700 590 860 520 1120 330 1330 330 1520 380 1600 420V900H0Z",
            "M0 600C200 540 420 600 640 570S1000 480 1200 510 1460 580 1600 560V900H0Z",
            "M0 700C260 640 520 730 800 700S1300 610 1600 680V900H0Z",
            "M0 800C240 730 560 810 860 800S1380 790 1600 750V900H0Z",
        ).map { PathParser().parsePathString(it).toPath() }
    }
    Canvas(modifier) {
        drawRect(
            Brush.verticalGradient(
                0f to Color(0xff4b2a55), 0.45f to Color(0xff9a4767), 0.75f to Color(0xffe58a78),
            ),
        )
        val by = maxOf(size.width / 1600, size.height / 900)
        val free = 1600 * by - size.width
        withTransform({
            translate(-(free / 2 + shift * by).coerceIn(0f, free), (size.height - 900 * by) / 2)
            scale(by, by, Offset.Zero)
        }) {
            val sun = Offset(1130f, 330f)
            drawCircle(Color(0x29ffd9a0), 190f, sun)
            drawCircle(Color(0xffffd9a0), 112f, sun)
            drawPath(hills[0], Brush.verticalGradient(listOf(Color(0xffa4456f), Color(0xff7a3263)), 330f, 900f))
            drawPath(hills[1], Color(0xff5d2859))
            drawPath(hills[2], Color(0xff3d1a43))
            drawPath(hills[3], Color(0xff23102a))
        }
        drawRect(
            Brush.verticalGradient(
                0f to Color(0xff1e0e22).copy(alpha = shade * 0.4f),
                0.6f to Color(0xff1e0e22).copy(alpha = shade),
                1f to Color(0xff1e0e22).copy(alpha = minOf(1f, shade * 1.9f)),
            ),
        )
    }
}
