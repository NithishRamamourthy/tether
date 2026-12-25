package app.tether

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.lerp
import kotlin.math.sin

/** One evening: the colours of the sky from above, of the hills from the back, and of the sun. */
private class Evening(val sky: List<Color>, val hills: List<Color>, val sun: Color)

private val desk = Evening(
    listOf(Color(0xff33203f), Color(0xff6b3355), Color(0xffb55d68)),
    listOf(Color(0xff7a3263), Color(0xff54234f), Color(0xff2b1330)),
    Color(0xe6ffd9a0),
)
private val calm = Evening(
    listOf(Color(0xff2f1d38), Color(0xff402348), Color(0xff4b2745)),
    listOf(Color(0xff4a2247), Color(0xff361738), Color(0xff231026)),
    Color(0x00ffd9a0),
)
private val night = Evening(
    listOf(Color(0xff191528), Color(0xff292238), Color(0xff3a2f4a)),
    listOf(Color(0xff3b3147), Color(0xff2c2338), Color(0xff1c1526)),
    Color(0x80cfc6dc),
)

private fun mix(a: Evening, b: Evening, by: Float) = Evening(
    a.sky.zip(b.sky) { x, y -> lerp(x, y, by) },
    a.hills.zip(b.hills) { x, y -> lerp(x, y, by) },
    lerp(a.sun, b.sun, by),
)

/** What the hills are when there are no readings for them. */
private val quiet = listOf(44, 52, 38).mapIndexed { hill, middle ->
    List(History.LENGTH) { i -> middle + 12 * sin(i / (7.2f + hill * 2.4f) + hill * 2) }
}

/** A line without gaps, or the [other] one if nothing is known. What came before is only landscape. */
private fun List<Float?>.orElse(other: List<Float>): List<Float> {
    if (lastOrNull() == null) return other
    var known = firstNotNullOf { it }
    val line = map { value -> (value ?: known).also { known = it }.coerceIn(4f, 98f) }
    val missing = History.LENGTH - line.size
    return List(missing) { i -> (line.first() + (other[i] - other[missing]) * 0.6f).coerceIn(4f, 98f) } + line
}

/**
 * The background of the panel. Where [live] is 1 the hills are the PC's last minute: the graphics card
 * at the back, the processor in the middle, the memory in front. Where it is 0 they are calm. While
 * the PC is [asleep], the [moon] is on those pages that have room for it.
 */
@Composable
fun Hills(history: History, asleep: Boolean, live: () -> Float, moon: () -> Float, modifier: Modifier) {
    val sleep by animateFloatAsState(if (asleep) 1f else 0f, tween(700), label = "night")
    val lines = remember(history) {
        listOf(history.gpu, history.cpu, history.memory).mapIndexed { i, line -> line.orElse(quiet[i]) }
    }
    val path = remember { Path() }
    Canvas(modifier) {
        val share = maxOf(live(), sleep)
        val evening = mix(mix(calm, desk, live()), night, sleep)
        val (low, middle, high) = evening.sky
        drawRect(Brush.verticalGradient(0f to low, 0.45f to middle, 0.78f to high))
        val upright = size.height > size.width
        val sun = if (upright) Offset(0.756f, 0.6f) else Offset(0.445f, 0.42f)
        val radius = if (upright) size.width * 0.137f else size.height * 0.095f
        val faint = evening.sun.copy(alpha = evening.sun.alpha * (1 - sleep * (1 - moon())))
        drawCircle(faint, radius, Offset(sun.x * size.width, sun.y * size.height))
        // As far down, and as high, as in `design/panel.html`.
        val feet = if (upright) listOf(0.742f, 0.806f, 0.927f) else listOf(0.68f, 0.79f, 0.98f)
        val heights = if (upright) listOf(0.142f, 0.148f, 0.108f) else listOf(0.23f, 0.295f, 0.23f)
        for (i in 0..2) {
            val line = lines[i].zip(quiet[i]) { a, b -> b + (a - b) * live() }
            ridge(path, line, feet[i], heights[i] * (0.5f + 0.5f * share))
            drawPath(path, evening.hills[i])
        }
    }
}

private fun DrawScope.ridge(path: Path, line: List<Float>, foot: Float, height: Float) {
    fun y(i: Int) = (foot - line[i] / 100 * height) * size.height
    val step = size.width / (line.size - 1)
    path.rewind()
    path.moveTo(0f, size.height)
    path.lineTo(0f, y(0))
    for (i in 1 until line.size) {
        val middle = (i - 0.5f) * step
        path.cubicTo(middle, y(i - 1), middle, y(i), i * step, y(i))
    }
    path.lineTo(size.width, size.height)
    path.close()
}
