package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class DesktopTest {
    private val heard = mutableListOf<String>()
    private var moved = 0 to 0
    private val out = object : Desktop.Out {
        override fun move(dx: Int, dy: Int) { moved = moved.first + dx to moved.second + dy }
        override fun button(button: Int, down: Boolean) { heard += "$button ${if (down) "down" else "up"}" }
        override fun wheel(horizontal: Boolean, delta: Int) { heard += if (delta > 0) "wheel up" else "wheel down" }
        override fun key(key: Key, down: Boolean) { heard += "${key.name} ${if (down) "down" else "up"}" }
        override fun keyboard() { heard += "keyboard" }
    }
    private val desktop = Desktop(out)

    private fun said() = heard.toList().also { heard.clear() }
    private fun press(controls: Int, now: Long = 0) = desktop.pad(PadState(), controls, now)

    @Test fun `holding the main button drags`() {
        press(PadState.A)
        assertEquals(listOf("1 down"), said())
        press(0)
        assertEquals(listOf("1 up"), said())
    }

    @Test fun `start counts when it is let go of, and not if the menu opened`() {
        press(PadState.START)
        assertEquals(emptyList<String>(), said())
        press(0)
        assertEquals(listOf("Enter down", "Enter up"), said())
        press(PadState.START)
        desktop.cancel()
        assertEquals(emptyList<String>(), said())
    }

    @Test fun `alt stays down while the windows are switched`() {
        press(PadState.RB, 0)
        press(0, 50)
        press(PadState.RB, 300)
        desktop.tick(1000, 0.01f, 1920)
        assertEquals(listOf("Alt down", "Tab down", "Tab up", "Tab down", "Tab up"), said())
        desktop.tick(1300, 0.01f, 1920)
        assertEquals(listOf("Alt up"), said())
    }

    @Test fun `arrows repeat and nothing stays down`() {
        press(PadState.DOWN, 0)
        desktop.tick(100, 0.01f, 1920)
        assertEquals(listOf("↓ down"), said())
        desktop.tick(500, 0.01f, 1920)
        assertEquals(listOf("↓ down"), said())
        press(PadState.DOWN or PadState.A, 510)
        desktop.cancel()
        assertEquals(setOf("1 up", "↓ up"), said().toSet() - "1 down")
    }

    @Test fun `the pointer follows the stick, slower while aiming`() {
        val right = PadState().apply { leftX = 32767 }
        desktop.pad(right, 0, 0)
        repeat(100) { desktop.tick(it.toLong(), 0.01f, 1920) }
        val fast = moved.first
        assertTrue("$fast", fast in 1600..1750 && moved.second == 0)
        moved = 0 to 0
        desktop.pad(right, PadState.LT, 0)
        repeat(100) { desktop.tick(it.toLong(), 0.01f, 1920) }
        assertTrue("${moved.first}", moved.first in fast / 5..fast / 3)
        moved = 0 to 0
        desktop.pad(PadState().apply { leftX = 3000; leftY = 2000 }, 0, 0)
        desktop.tick(0, 1f, 1920)
        assertEquals(0 to 0, moved)
    }

    @Test fun `pushing up moves up and scrolls up`() {
        desktop.pad(PadState().apply { leftY = 32767; rightY = 32767 }, 0, 0)
        desktop.tick(0, 0.1f, 1920)
        assertTrue(moved.second < 0)
        assertEquals(listOf("wheel up"), said())
    }

    @Test fun `games get the buttons that were chosen, and triggers keep their way`() {
        val state = PadState().apply { buttons = PadState.A or PadState.B; leftTrigger = 40; rightTrigger = 200 }
        val usual = forGame(state, 0, 0f) { it }
        assertEquals(listOf(state.buttons, 40, 200), listOf(usual.buttons, usual.leftTrigger, usual.rightTrigger))
        val other = forGame(state, PadState.B, 0f) {
            when (it) {
                PadState.A -> PadState.LT
                PadState.RT -> PadState.X
                else -> it
            }
        }
        assertEquals(listOf(PadState.X, 255, 0), listOf(other.buttons, other.leftTrigger, other.rightTrigger))
    }

    @Test fun `games get the buttons that nobody can change`() {
        val state = PadState().apply { buttons = PadState.GUIDE or PadState.TOUCHPAD }
        assertEquals(state.buttons, forGame(state, 0, 0f) { 0 }.buttons)
        assertEquals(PadState.GUIDE, forGame(state, PadState.TOUCHPAD, 0f) { it }.buttons)
    }

    @Test fun `every row of the keyboard is equally wide`() {
        for (row in Board.layers.flatten()) assertEquals(15f, row.map { it.width }.sum(), 0.01f)
    }
}
