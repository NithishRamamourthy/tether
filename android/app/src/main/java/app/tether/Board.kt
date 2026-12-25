package app.tether

import android.os.Handler
import android.os.Looper
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs

/** A keyboard for controllers and remotes. */
object Board {
    /** What the keyboard types into. */
    interface Sink {
        /** Only digits make sense. */
        val digits: Boolean get() = false
        fun type(text: String)
        fun press(key: Key)
    }

    /** The PC. */
    object Pc : Sink {
        override fun type(text: String) = Keyboard.type(text)
        override fun press(key: Key) = Keyboard.press(key)
    }

    enum class Special { SHIFT, LAYER, DONE }

    class Cell(
        val label: String,
        val width: Float = 1f,
        val text: String? = null,
        val shifted: String? = null,
        val key: Key? = null,
        val special: Special? = null,
    )

    private val ctrl = Keyboard.held[0]
    private val alt = Keyboard.held[1]
    private val shiftKey = Keyboard.held[2]
    private val win = Keyboard.held[3]
    private val enter = Key("Enter", 0x1C)
    private val left = Key("←", 0x4B, true)
    private val right = Key("→", 0x4D, true)

    private fun letters(text: String) = text.map { c ->
        val one = c.toString()
        // Some letters have no large form of one letter.
        val large = one.uppercase().takeIf { it.length == 1 } ?: one
        Cell(one, 1f, one, large)
    }

    private fun pairs(small: String, large: String) =
        small.zip(large) { a, b -> Cell(a.toString(), 1f, a.toString(), b.toString()) }

    private fun key(key: Key, width: Float, label: String = key.name) = Cell(label, width, key = key)

    private val bottom = listOf(
        key(win, 1.25f), key(alt, 1.25f), Cell("áé F1", 2f, special = Special.LAYER),
        Cell("Space", 6.75f, " "),
        key(left, 1.25f), key(Key("↓", 0x50, true), 1.25f), key(right, 1.25f),
    )

    /** Every row is 15 wide. */
    val layers = listOf(
        listOf(
            listOf(key(Key("Esc", 0x01), 1f)) + pairs("1234567890-=", "!@#$%^&*()_+") +
                key(Keyboard.BACKSPACE, 2f, "Delete"),
            listOf(key(Key("Tab", 0x0F), 1.5f)) + letters("qwertyuiop") + pairs("[]", "{}") +
                Cell("\\", 1.5f, "\\", "|"),
            listOf(Cell("Shift", 1.75f, special = Special.SHIFT)) + letters("asdfghjkl") +
                pairs(";'", ":\"") + key(enter, 2.25f),
            listOf(key(ctrl, 1.25f)) + letters("zxcvbnm") + pairs(",./", "<>?") +
                key(Key("↑", 0x48, true), 1.25f) + key(Key("Del", 0x53, true), 1.25f) +
                Cell("Done", 1.25f, special = Special.DONE),
            bottom,
        ),
        listOf(
            listOf(key(Key("Esc", 0x01), 1f)) +
                (1..10).map { key(Key("F$it", 0x3A + it), 1f) } +
                key(Key("F11", 0x57), 1f) + key(Key("F12", 0x58), 1f) + key(Keyboard.BACKSPACE, 2f, "Delete"),
            listOf(
                key(Key("Home", 0x47, true), 1.5f), key(Key("End", 0x4F, true), 1.5f),
                key(Key("PgUp", 0x49, true), 1.5f), key(Key("PgDn", 0x51, true), 1.5f),
            ) + pairs("€£¥°§`~«»", "€£¥°§`~«»"),
            listOf(Cell("Shift", 1.75f, special = Special.SHIFT)) + letters("àáâãäåæçèéê") +
                key(enter, 2.25f),
            listOf(key(ctrl, 1.25f)) + letters("ëìíîïñòóôöõ") +
                key(Key("Del", 0x53, true), 1.5f) + Cell("Done", 1.25f, special = Special.DONE),
            listOf(
                key(win, 1.25f), key(alt, 1.25f), Cell("abc", 2f, special = Special.LAYER),
            ) + letters("øùúûüß") + pairs("¿", "¡") + Cell("Space", 1f, " ") +
                key(left, 1.25f) + key(right, 1.25f),
        ),
    )
    val digits = listOf("123", "456", "789").map { row -> row.map { Cell("$it", 1f, "$it") } } +
        listOf(listOf(key(Keyboard.BACKSPACE, 1f, "Delete"), Cell("0", 1f, "0"), Cell("Done", 1f, special = Special.DONE)))

    var sink by mutableStateOf<Sink?>(null)
        private set
    val open get() = sink != null
    var layer by mutableIntStateOf(0)
        private set
    var row by mutableIntStateOf(0)
        private set
    var column by mutableIntStateOf(0)
        private set

    /** 1 for the next letter, 2 until it is pressed again. */
    var shift by mutableIntStateOf(0)
        private set
    val rows get() = if (sink?.digits == true) digits else layers[layer]

    private var held = 0
    private var repeating: (() -> Unit)? = null
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private val again = object : Runnable {
        override fun run() {
            repeating?.invoke() ?: return
            main.postDelayed(this, REPEAT_EVERY)
        }
    }

    fun open(sink: Sink) {
        this.sink = sink
        layer = 0
        shift = 0
        // In the middle, from where every key is near.
        row = if (sink.digits) 1 else 2
        column = if (sink.digits) 1 else 5
    }

    fun close() {
        if (sink == null) return
        letGo()
        sink = null
        Keyboard.letGo()
    }

    fun letGo() {
        held = 0
        repeating = null
        main.removeCallbacks(again)
    }

    private fun repeat(work: () -> Unit) {
        work()
        main.removeCallbacks(again)
        repeating = work
        main.postDelayed(again, REPEAT_AFTER)
    }

    /** The buttons of a controller that are down. */
    fun pad(controls: Int, state: PadState) {
        var now = controls
        if (state.leftX > HALF) now = now or PadState.RIGHT
        if (state.leftX < -HALF) now = now or PadState.LEFT
        if (state.leftY > HALF) now = now or PadState.UP
        if (state.leftY < -HALF) now = now or PadState.DOWN
        val new = now and held.inv()
        if (now != held) {
            repeating = null
            main.removeCallbacks(again)
        }
        held = now
        fun pressed(control: Int) = new and control != 0
        when {
            pressed(PadState.UP) -> repeat { move(0, -1) }
            pressed(PadState.DOWN) -> repeat { move(0, 1) }
            pressed(PadState.LEFT) -> repeat { move(-1, 0) }
            pressed(PadState.RIGHT) -> repeat { move(1, 0) }
            pressed(PadState.A) -> {
                val cell = rows[row][column]
                val repeats = cell.key != null && cell.key !in Keyboard.held && cell.key != enter
                if (repeats) repeat { press(cell) } else press(cell)
            }
            pressed(PadState.X) -> repeat { press(Keyboard.BACKSPACE) }
            pressed(PadState.Y) -> type(" ")
            pressed(PadState.LB) -> repeat { press(left) }
            pressed(PadState.RB) -> repeat { press(right) }
            pressed(PadState.START) -> press(enter)
            pressed(PadState.L3) -> turnShift()
            pressed(PadState.LT) || pressed(PadState.RT) -> turnLayer()
            pressed(PadState.B) -> close()
        }
    }

    fun move(x: Int, y: Int) {
        val rows = rows
        if (x != 0) {
            column = (column + x).mod(rows[row].size)
            return
        }
        val middle = middle(rows[row], column)
        row = (row + y).mod(rows.size)
        // The key that is most nearly above or below, since the keys have different widths.
        column = rows[row].indices.minBy { abs(middle(rows[row], it) - middle) }
    }

    private fun middle(row: List<Cell>, column: Int) =
        row.take(column).sumOf { it.width.toDouble() } + row[column].width / 2

    fun label(cell: Cell) = if (shift > 0) cell.shifted ?: cell.label else cell.label

    fun choose(cell: Cell) {
        for ((y, row) in rows.withIndex()) {
            val x = row.indexOf(cell)
            if (x >= 0) {
                this.row = y
                column = x
            }
        }
        press(cell)
    }

    fun press(cell: Cell) {
        when {
            cell.special == Special.DONE -> close()
            cell.special == Special.SHIFT -> turnShift()
            cell.special == Special.LAYER -> turnLayer()
            cell.text != null -> type(if (shift > 0) cell.shifted ?: cell.text else cell.text)
            cell.key != null && cell.key in Keyboard.held -> if (sink == Pc) Keyboard.hold(cell.key)
            cell.key != null -> press(cell.key)
        }
    }

    private fun turnShift() {
        shift = (shift + 1) % 3
    }

    private fun turnLayer() {
        if (sink?.digits == true) return
        layer = 1 - layer
        column = column.coerceAtMost(rows[row].lastIndex)
    }

    private fun type(text: String) {
        sink?.type(text)
        if (shift == 1) shift = 0
    }

    private fun press(key: Key) {
        // Shift with an arrow marks text.
        if (sink == Pc && shift > 0 && shiftKey !in Keyboard.waiting) Keyboard.hold(shiftKey)
        sink?.press(key)
        if (shift == 1) shift = 0
    }

    private const val HALF = 18000
    private const val REPEAT_AFTER = 380L
    private const val REPEAT_EVERY = 95L

    /** How much of the screen it covers. */
    val HEIGHT = 272.dp
}

@Composable
fun BoardView(brand: Brand, modifier: Modifier) {
    if (!Board.open) return
    BackHandler { Board.close() }
    val digits = Board.sink?.digits == true
    Column(
        modifier.fillMaxWidth().height(Board.HEIGHT).background(Look.deep).padding(48.dp, 8.dp, 48.dp, 6.dp),
        Arrangement.spacedBy(5.dp),
        Alignment.CenterHorizontally,
    ) {
        for ((y, row) in Board.rows.withIndex()) {
            Row(
                Modifier.weight(1f).widthIn(max = if (digits) 300.dp else 900.dp).fillMaxWidth(),
                Arrangement.spacedBy(5.dp),
            ) {
                for ((x, cell) in row.withIndex()) {
                    val here = Board.row == y && Board.column == x
                    val on = cell.key in Keyboard.waiting && cell.key != null ||
                        cell.special == Board.Special.SHIFT && Board.shift > 0
                    val shape = RoundedCornerShape(9.dp)
                    Box(
                        Modifier
                            .weight(cell.width)
                            .fillMaxHeight()
                            .background(
                                when {
                                    on -> Look.accent
                                    here -> Color(0xff7a5676)
                                    cell.text != null -> Look.soft
                                    else -> Color(0xff38263a)
                                },
                                shape,
                            )
                            .ring(here, shape)
                            .pointerInput(cell) { detectTapGestures { Board.choose(cell) } },
                        Alignment.Center,
                    ) {
                        val locked = cell.special == Board.Special.SHIFT && Board.shift == 2
                        Words(
                            if (locked) "SHIFT" else Board.label(cell),
                            size = if (cell.text != null && cell.label.length == 1) 19.sp else 14.sp,
                            color = if (on) Look.onAccent else Look.text,
                            weight = 500,
                            lines = 1,
                        )
                    }
                }
            }
        }
        if (brand == Brand.NONE) {
            Hints(brand, listOf(PadState.A to "Type", PadState.B to "Close"))
        } else if (digits) {
            Hints(brand, listOf(PadState.A to "Type", PadState.X to "Delete", PadState.B to "Close"))
        } else {
            Hints(
                brand,
                listOf(
                    PadState.A to "Type", PadState.X to "Delete", PadState.Y to "Space", PadState.LB to "Cursor",
                    PadState.RT to "More keys", PadState.L3 to "Shift", PadState.START to "Enter", PadState.B to "Close",
                ),
            )
        }
    }
}
