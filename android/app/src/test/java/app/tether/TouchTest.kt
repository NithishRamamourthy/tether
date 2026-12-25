package app.tether

import org.junit.Assert.assertEquals
import org.junit.Test

class TouchTest {
    private val heard = mutableListOf<String>()
    private val out = object : Direct.Out {
        override fun move(dx: Int, dy: Int) { heard += "move" }
        override fun button(button: Int, down: Boolean) { heard += "$button ${if (down) "down" else "up"}" }
        override fun wheel(horizontal: Boolean, delta: Int) { heard += if (delta > 0) "wheel up" else "wheel down" }
        override fun point(x: Float, y: Float) { heard += "point ${x.toInt()} ${y.toInt()}" }
    }
    private val pad = Trackpad(out, 1f)
    private val direct = Direct(out, 1f)

    @Test fun `a tap clicks`() {
        pad.down(0, 10f, 10f, 0)
        pad.move(0, 11f, 10f)
        pad.up(0, 100)
        assertEquals(listOf("1 down", "1 up"), heard)
    }

    @Test fun `two fingers click right`() {
        pad.down(0, 10f, 10f, 0)
        pad.down(1, 60f, 10f, 20)
        pad.up(0, 90)
        pad.up(1, 100)
        assertEquals(listOf("2 down", "2 up"), heard)
    }

    @Test fun `a long touch is no click`() {
        pad.down(0, 10f, 10f, 0)
        pad.up(0, 900)
        assertEquals(emptyList<String>(), heard)
    }

    @Test fun `a tap and then a movement drags`() {
        pad.down(0, 10f, 10f, 0)
        pad.up(0, 80)
        heard.clear()
        pad.down(0, 10f, 10f, 200)
        pad.move(0, 40f, 10f)
        pad.up(0, 500)
        assertEquals(listOf("1 down", "move", "1 up"), heard)
    }

    @Test fun `the page follows two fingers`() {
        pad.down(0, 10f, 10f, 0)
        pad.down(1, 60f, 10f, 10)
        for (y in 20..60 step 10) {
            pad.move(0, 10f, y.toFloat())
            pad.move(1, 60f, y.toFloat())
        }
        pad.up(0, 400)
        pad.up(1, 400)
        assertEquals(setOf("wheel up"), heard.toSet())
    }

    @Test fun `touching the picture clicks there`() {
        direct.down(0, 30f, 40f, 0)
        direct.up(0, 100)
        assertEquals(listOf("point 30 40", "1 down", "1 up"), heard)
    }

    @Test fun `only what changed is typed`() {
        assertEquals(Edit(0, "lo"), edit("hel", "hello"))
        assertEquals(Edit(2, "he"), edit("I teh", "I the"))
        assertEquals(Edit(1, ""), edit("a😀", "a"))
        assertEquals(Edit(1, "😁"), edit("a😀", "a😁"))
    }

    @Test fun `between two directions both count`() {
        assertEquals(PadState.UP or PadState.RIGHT, PadState.cross(0.7f, -0.7f))
        assertEquals(PadState.LEFT, PadState.cross(-1f, 0.1f))
        assertEquals(0, PadState.cross(0.1f, 0.1f))
    }
}
