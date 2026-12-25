package app.tether

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.first

/**
 * One evening. The sun is [across] the width, from 0 to 1, and [down] from the top, and the four
 * [hills] begin that far from the top and are [bent] as much as usual, or less. With [load] the first
 * three rise with the last minute of the PC, by [rise] at most, and the one at the back by more.
 */
data class Scene(
    val across: Float,
    val down: Dp,
    val hills: List<Dp>,
    val asleep: Boolean,
    val radius: Dp = 40.dp,
    val load: Boolean = false,
    val rise: Dp = 0.dp,
    val bent: Float = 1f,
)

/** The landscape is one and the same for all pages, so that the sun travels when a page changes. */
object Sky {
    var scene by mutableStateOf(Scene(0.2f, 300.dp, listOf(330.dp, 390.dp, 456.dp, 560.dp), false))
}

@Composable
fun Behind(scene: Scene) = SideEffect { Sky.scene = scene }

/** How far hills differ from their height, in dp from left to right. There are two kinds in turn. */
private val shapes = listOf(
    listOf(0f, -2f, -46f, -6f, 34f, 16f, -26f),
    listOf(0f, -44f, 18f, -6f, -30f, -26f, -4f),
).map { (a, b, c, d, e, f, g) ->
    List(History.LENGTH) { i ->
        val x = i / (History.LENGTH - 1f)
        if (x < 0.52f) bend(x, 0f, 0.2f, 0.32f, 0.52f, a, b, c, d) else bend(x, 0.52f, 0.72f, 0.86f, 1f, d, e, f, g)
    }
}

private operator fun List<Float>.component6() = this[5]
private operator fun List<Float>.component7() = this[6]

/** The height at [x] of the curve with these four points. */
private fun bend(x: Float, x0: Float, x1: Float, x2: Float, x3: Float, a: Float, b: Float, c: Float, d: Float): Float {
    fun at(t: Float, a: Float, b: Float, c: Float, d: Float): Float {
        val u = 1 - t
        return u * u * u * a + 3 * u * u * t * b + 3 * u * t * t * c + t * t * t * d
    }
    var (low, high) = 0f to 1f
    repeat(16) {
        val t = (low + high) / 2
        if (at(t, x0, x1, x2, x3) < x) low = t else high = t
    }
    return at(low, a, b, c, d)
}

/** Without gaps, from 0 to 1. Before the first reading the hill is as high as with it. */
private fun List<Float?>.whole(): List<Float> {
    var known = firstNotNullOfOrNull { it } ?: 0f
    val line = map { value -> ((value ?: known).also { known = it } / 100).coerceIn(0f, 1f) }
    return List(maxOf(0, History.LENGTH - line.size)) { line.firstOrNull() ?: 0f } + line
}

/** Where no page has words. */
private val stars = listOf(
    0.93f to 0.16f, 0.83f to 0.35f, 0.9f to 0.27f, 0.36f to 0.36f, 0.66f to 0.31f, 0.02f to 0.27f, 0.5f to 0.34f, 0.975f to 0.4f,
)

/** Quick at first, then coming to rest. */
val SETTLE = CubicBezierEasing(0.2f, 0.7f, 0.2f, 1f)

@Composable
fun Landscape(modifier: Modifier = Modifier) {
    val scene = Sky.scene
    val slow = tween<Dp>(900, easing = SETTLE)
    val across by animateFloatAsState(scene.across, tween(900, easing = SETTLE), label = "sun")
    val down by animateDpAsState(scene.down, slow, label = "sun")
    val radius by animateDpAsState(scene.radius, slow, label = "sun")
    val hills = scene.hills.map { animateDpAsState(it, slow, label = "hill") }
    val live by animateFloatAsState(if (scene.load) 1f else 0f, tween(600), label = "load")
    val rise by animateDpAsState(scene.rise, slow, label = "load")
    val bent by animateFloatAsState(scene.bent, tween(900, easing = SETTLE), label = "hill")
    val night by animateFloatAsState(if (scene.asleep) 1f else 0f, tween(600), label = "night")
    val colours = (if (scene.asleep) Look.night else Look.sky).map { animateColorAsState(it, tween(600), label = "sky") }
    val history = PanelModel.history
    val lines = remember(history) { listOf(history.gpu, history.cpu, history.memory).map { it.whole() } }
    val path = remember { Path() }
    Canvas(modifier.fillMaxSize()) {
        drawRect(colours[0].value)
        for ((x, y) in stars) drawCircle(Look.onHill.copy(alpha = night), 1.5.dp.toPx(), Offset(x * size.width, y * size.height))
        drawCircle(Look.sun, radius.toPx(), Offset(across * size.width, down.toPx()))
        for ((i, hill) in hills.withIndex()) {
            val shape = shapes[i % 2]
            // Behind it are no words.
            val high = rise.toPx() * if (i == 0) 4 else 1
            ridge(path, hill.value.toPx()) { at ->
                val by = lines.getOrNull(i)?.get(at) ?: 0f
                shape[at].dp.toPx() * bent - by * live * high
            }
            drawPath(path, colours[i + 1].value)
        }
    }
}

private fun DrawScope.ridge(path: Path, foot: Float, shape: (Int) -> Float) {
    val last = History.LENGTH - 1
    val step = size.width / last
    path.rewind()
    path.moveTo(0f, size.height)
    path.lineTo(0f, foot + shape(0))
    // Through the middles, so that it has no corners.
    for (i in 1 until last) path.quadraticTo(i * step, foot + shape(i), (i + 0.5f) * step, foot + (shape(i) + shape(i + 1)) / 2)
    path.lineTo(size.width, foot + shape(last))
    path.lineTo(size.width, size.height)
    path.close()
}

// The PC and the TV that stand in the landscape.

/** What a TV that is drawn shows. */
enum class Shows { NOTHING, GAME, DESKTOP, MORE }

private val wallHills = listOf(
    "M0 108Q50 60 105 104T215 92T310 98T400 76V225H0Z", "M0 146Q60 118 125 142T250 132T400 124V225H0Z",
    "M0 178Q70 152 145 174T290 164T400 168V225H0Z", "M0 203Q80 188 160 206T400 197V225H0Z",
).map { PathParser().parsePathString(it).toPath() }

/** The usual picture on a screen, as long as nothing is known of the real one. [part] is what is seen of it. */
private fun DrawScope.wall(at: Rect, part: Rect = Rect(0f, 0f, 400f, 225f)) = clipRect(at.left, at.top, at.right, at.bottom) {
    val by = maxOf(at.width / part.width, at.height / part.height)
    withTransform({
        translate(at.center.x - part.center.x * by, at.center.y - part.center.y * by)
        scale(by, by, Offset.Zero)
    }) {
        drawRect(Look.wall[0], size = Size(400f, 225f))
        drawCircle(Look.sun, 27f, Offset(265f, 72f))
        wallHills.forEachIndexed { i, hill -> drawPath(hill, Look.wall[i + 1]) }
    }
}

private fun DrawScope.fill(picture: ImageBitmap, at: Rect) = clipRect(at.left, at.top, at.right, at.bottom) {
    val by = maxOf(at.width / picture.width, at.height / picture.height)
    val (wide, high) = picture.width * by to picture.height * by
    drawImage(
        picture,
        dstOffset = IntOffset((at.center.x - wide / 2).toInt(), (at.center.y - high / 2).toInt()),
        dstSize = IntSize(wide.toInt() + 1, high.toInt() + 1),
    )
}

/** 220 by 143, of which the foot is the last 17. */
private fun DrawScope.monitor(picture: ImageBitmap?, asleep: Boolean) {
    drawRoundRect(Look.metal, Offset(66f, 139f), Size(88f, 4f), CornerRadius(2f))
    drawRect(Look.metal, Offset(94f, 125f), Size(32f, 15f))
    drawRoundRect(Look.bezel, size = Size(220f, 126f), cornerRadius = CornerRadius(6f))
    val screen = Rect(5f, 5f, 215f, 121f)
    when {
        asleep -> drawRect(Color(0xff18111f), screen.topLeft, screen.size)
        picture != null -> fill(picture, screen)
        else -> wall(screen)
    }
}

/** 250 by 162, with its feet. */
private fun DrawScope.television(picture: ImageBitmap?, shows: Shows) {
    for ((from, to) in listOf(52f to 43f, 198f to 207f)) {
        drawLine(Look.metal, Offset(from, 146f), Offset(to, 159f), 5f, StrokeCap.Round)
    }
    drawRoundRect(Look.bezel, size = Size(250f, 146f), cornerRadius = CornerRadius(4f))
    val screen = Rect(4f, 4f, 246f, 142f)
    when (shows) {
        Shows.NOTHING -> drawRect(Color(0xff33253a), screen.topLeft, screen.size)
        // Where the PC's own screen ends, this one goes on.
        Shows.MORE -> wall(screen, Rect(262f, 70f, 400f, 148f))
        else -> if (picture != null) fill(picture, screen) else wall(screen)
    }
    if (shows != Shows.DESKTOP) return
    fun window(x: Float, y: Float, wide: Float, high: Float, color: Color) =
        drawRoundRect(color, Offset(x, y), Size(wide, high), CornerRadius(3f))
    window(26f, 26f, 92f, 66f, Color(0xfffdf6f1))
    for ((y, wide) in listOf(38f to 52f, 50f to 66f, 62f to 40f)) window(34f, y, wide, 4f, Color(0xffb79aa9))
    window(98f, 52f, 104f, 66f, Color(0xfff3e3ea))
    for (x in listOf(106f, 138f, 170f)) window(x, 64f, 24f, 20f, Color(0xffa94c78))
}

/** The PC, as large as fits, standing at the bottom. */
@Composable
fun PcPicture(name: String, picture: ImageBitmap?, asleep: Boolean, modifier: Modifier) = Canvas(
    modifier.semantics {
        role = Role.Image
        contentDescription = "$name, ${if (asleep) "asleep" else "with its screen on"}"
    },
) {
    val by = minOf(size.width / 220, size.height / 143)
    translate((size.width - 220 * by) / 2, size.height - 143 * by) { scale(by, by, Offset.Zero) { monitor(picture, asleep) } }
}

/** The PC and this TV side by side. */
@Composable
fun BothPictures(name: String, picture: ImageBitmap?, asleep: Boolean, shows: Shows, modifier: Modifier) = Canvas(
    modifier.semantics {
        role = Role.Image
        contentDescription = "$name and this TV"
    },
) {
    val by = minOf(size.width / 470, size.height / 162)
    withTransform({
        translate((size.width - 470 * by) / 2, size.height - 162 * by)
        scale(by, by, Offset.Zero)
    }) {
        withTransform({ translate(8f, 38f); scale(0.86f, 0.86f, Offset.Zero) }) { monitor(picture, asleep) }
        translate(212f, 0f) { television(picture, if (asleep) Shows.NOTHING else shows) }
    }
}
