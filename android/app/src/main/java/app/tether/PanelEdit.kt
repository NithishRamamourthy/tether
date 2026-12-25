package app.tether

import androidx.compose.animation.core.animateIntOffsetAsState
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import kotlin.math.roundToInt

// Arranging the widgets. What moves where is decided in `PanelLayout.kt`.

/** A widget under a finger. */
private data class Drag(val id: String, val resize: Boolean, val by: Offset, val finger: Float)

/** The page while it is arranged. [scroll] is that of the page, whose visible part is [view] high. */
@Composable
fun EditedWidgets(page: PanelPage, pc: Pc, grid: Grid, scroll: ScrollState, view: Int) {
    val density = LocalDensity.current
    // A phone that is turned meanwhile has another grid.
    var drag by remember(grid) { mutableStateOf<Drag?>(null) }
    val places = Arrange.places(page, grid.hold)
    val target = drag?.let { now ->
        val place = places[now.id] ?: return@let null
        val x = with(density) { (now.by.x / grid.column.toPx()).roundToInt() }
        val y = with(density) { (now.by.y / grid.row.toPx()).roundToInt() }
        if (now.resize) place.copy(w = place.w + x, h = place.h + y) else place.copy(x = place.x + x, y = place.y + y)
    }
    // As it will be when the finger goes up.
    val preview = remember(page, drag?.id, target) {
        if (target == null) page else Arrange.move(page, grid.hold, drag!!.id, target)
    }
    val next = Arrange.places(preview, grid.hold)
    val latest by rememberUpdatedState(preview)

    // At the edges the page moves along, so that one can get anywhere.
    LaunchedEffect(drag != null) {
        while (drag != null) {
            withFrameNanos {}
            val now = drag ?: break
            val edge = with(density) { 44.dp.toPx() }
            val by = if (now.finger < edge) -edge / 5 else if (now.finger > view - edge) edge / 5 else 0f
            val moved = if (by != 0f) scroll.scrollBy(by) else 0f
            if (moved != 0f) drag = drag?.let { it.copy(by = it.by + Offset(0f, moved)) }
        }
    }
    // A new widget may be further down.
    var known by remember { mutableStateOf(page.widgets.map(Widget::id)) }
    LaunchedEffect(page) {
        val new = page.widgets.lastOrNull()?.takeIf { it.id !in known }
        known = page.widgets.map(Widget::id)
        places[new?.id]?.let { scroll.animateScrollTo(with(density) { grid.y(it).roundToPx() }) }
    }

    // One row more, to make room at the end. The room above is for the buttons at the corners.
    Box(Modifier.fillMaxWidth().padding(top = 16.dp).height(grid.height(next.values) + grid.row)) {
        for (widget in page.widgets) {
            val kind = widget.kind ?: continue
            val old = places[widget.id] ?: continue
            val place = next[widget.id] ?: old
            key(widget.id) {
                val mine = drag?.takeIf { it.id == widget.id }
                val cell = with(density) { IntOffset(grid.x(place).roundToPx(), grid.y(place).roundToPx()) }
                val calm by animateIntOffsetAsState(cell, label = "place")
                val begin = with(density) { IntOffset(grid.x(old).roundToPx(), grid.y(old).roundToPx()) }
                if (mine != null) Shadow(grid, place)
                val at = when {
                    mine == null -> calm
                    mine.resize -> begin
                    else -> begin + IntOffset(mine.by.x.roundToInt(), mine.by.y.roundToInt())
                }
                val shown = if (mine == null) place else old
                val more = if (mine?.resize == true) mine.by else Offset.Zero
                val width = maxOf(grid.width(shown) + with(density) { more.x.toDp() }, 60.dp)
                val height = maxOf(grid.height(shown) + with(density) { more.y.toDp() }, 40.dp)
                Box(Modifier.zIndex(if (mine == null) 0f else 1f).offset { at }.size(width, height)) {
                    // Its own buttons do nothing now, and a screen reader hears only what can be done here.
                    Box(Modifier.fillMaxSize().clearAndSetSemantics {}) { WidgetOf(widget, pc, grid.hold) }
                    val start by rememberUpdatedState(begin.y)
                    val foot by rememberUpdatedState(begin.y + with(density) { grid.height(old).roundToPx() })
                    fun gesture(resize: Boolean) = Modifier.pointerInput(widget.id, resize, grid) {
                        detectDragGestures(
                            onDragStart = {
                                val top = if (resize) foot else start
                                drag = Drag(widget.id, resize, Offset.Zero, top + it.y - scroll.value)
                            },
                            onDragEnd = {
                                val done = latest
                                drag = null
                                PanelModel.change(PanelModel.layout.change(page.id) { done })
                            },
                            onDragCancel = { drag = null },
                        ) { change, by ->
                            change.consume()
                            drag = drag?.let { it.copy(by = it.by + by, finger = it.finger + by.y) }
                        }
                    }
                    Box(
                        Modifier.fillMaxSize()
                            .then(gesture(false))
                            .semantics {
                                contentDescription = kind.title
                                customActions = actions(page, grid.hold, widget.id, old)
                            }
                            .drawBehind {
                                val out = 5.dp.toPx()
                                drawRoundRect(
                                    Color(0x9cffffff),
                                    Offset(-out, -out),
                                    Size(size.width + 2 * out, size.height + 2 * out),
                                    CornerRadius(8.dp.toPx()),
                                    style = Stroke(1.8.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(5.dp.toPx(), 5.dp.toPx()))),
                                )
                            },
                    )
                    Corner(
                        PanelIcons.CLOSE,
                        Modifier.align(Alignment.TopStart).offset((-22).dp, (-22).dp)
                            .clickable(null, null, role = Role.Button) {
                                PanelModel.change(PanelModel.layout.change(page.id) { Arrange.remove(it, widget.id) })
                            }
                            .semantics { contentDescription = "Remove ${kind.title}" },
                    )
                    Corner(
                        PanelIcons.SIZE,
                        Modifier.align(Alignment.BottomEnd).offset(20.dp, 18.dp).then(gesture(true)).clearAndSetSemantics {},
                    )
                }
            }
        }
    }
}

/** Where the widget will land. */
@Composable
private fun Shadow(grid: Grid, place: Place) = Box(
    Modifier
        .offset(grid.x(place), grid.y(place))
        .size(grid.width(place), grid.height(place))
        .background(Color(0x30ffffff), RoundedCornerShape(8.dp)),
)

/** A button at the corner of a widget. So near to the edge, Android would take it for going back. */
@Composable
private fun Corner(icon: String, modifier: Modifier) = Box(modifier.systemGestureExclusion().size(48.dp), Alignment.Center) {
    Box(Modifier.size(32.dp).shadow(4.dp, CircleShape).background(Look.text, CircleShape), Alignment.Center) {
        Icon(icon, 18.dp, Look.onAccent, 1.9f)
    }
}

/** The same as with a finger, for those who use a screen reader. */
private fun actions(page: PanelPage, hold: Hold, id: String, at: Place): List<CustomAccessibilityAction> {
    fun action(name: String, to: Place) = CustomAccessibilityAction(name) {
        PanelModel.change(PanelModel.layout.change(page.id) { Arrange.move(it, hold, id, to) })
        true
    }
    return listOf(
        action("Move left", at.copy(x = at.x - 1)),
        action("Move right", at.copy(x = at.x + 1)),
        action("Move up", at.copy(y = at.y - 1)),
        action("Move down", at.copy(y = at.y + 1)),
        action("Wider", at.copy(w = at.w + 1)),
        action("Narrower", at.copy(w = at.w - 1)),
        action("Taller", at.copy(h = at.h + 1)),
        action("Shorter", at.copy(h = at.h - 1)),
    )
}

/** What can be put on the page. */
@Composable
fun Tray(pager: PagerState, modifier: Modifier, padding: PaddingValues, bottom: Dp) {
    val page = PanelModel.layout.pages.getOrNull(pager.currentPage) ?: return
    Column(
        modifier
            .fillMaxWidth()
            .background(Look.deep, RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp))
            // So that nothing below feels the finger.
            .pointerInput(Unit) {}
            .padding(top = 10.dp, bottom = bottom),
    ) {
        Row(Modifier.fillMaxWidth().padding(padding), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Words("Add to this page", Modifier.weight(1f), size = 15.sp, weight = 600, lines = 1)
            Pill("Pages") { PanelModel.sheet = Sheet.OnePage(page.id) }
            Pill("Done", main = true) { PanelModel.editing = false }
        }
        val full = page.widgets.size >= Arrange.MOST_WIDGETS
        Row(Modifier.padding(top = 10.dp).horizontalScroll(rememberScrollState()).padding(padding).padding(bottom = 6.dp), Arrangement.spacedBy(10.dp)) {
            for (kind in Kind.entries) {
                Pill(kind.title, enabled = !full) {
                    val id = PanelModel.layout.newId()
                    PanelModel.change(PanelModel.layout.change(page.id) { Arrange.add(it, kind, id) })
                }
            }
        }
    }
}
