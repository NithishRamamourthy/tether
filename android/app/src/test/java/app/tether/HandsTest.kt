package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class HandsTest {
    private fun Touch.all() = generateSequence(::next).toList()

    @Test
    fun aClickIsATapAndMovesAreGathered() {
        val touch = Touch()
        touch.move(9 to 9)
        assertNull(touch.next())
        touch.down(1 to 1)
        touch.move(2 to 2)
        touch.move(5 to 5)
        touch.up()
        touch.up()
        val pieces = touch.all()
        assertEquals(listOf(1 to 1, 5 to 5, 5 to 5), pieces.map { it.to })
        assertEquals(listOf(1 to 1, 1 to 1, 5 to 5), pieces.map { it.from })
        assertEquals(listOf(true, false, false), pieces.map { it.first })
        assertEquals(listOf(false, false, true), pieces.map { it.last })
    }

    @Test
    fun aCancelledTouchEndsAndTheNextOneWorks() {
        val touch = Touch()
        touch.down(1 to 1)
        touch.next()
        touch.move(2 to 2)
        touch.cancelled()
        touch.move(3 to 3)
        touch.up()
        assertNull(touch.next())
        touch.down(4 to 4)
        touch.up()
        assertEquals(listOf(true, false), touch.all().map { it.first })
    }

    @Test
    fun theWheelSwipesAndNeverWithoutEnd() {
        val touch = Touch()
        repeat(100) { touch.swipe(5 to 50, 5 to 20) }
        val pieces = touch.all()
        assertTrue(pieces.size <= 12)
        assertEquals(pieces.count { it.first }, pieces.count { it.last })
        touch.down(1 to 1)
        touch.swipe(5 to 50, 5 to 20)
        assertEquals(1, touch.all().size)
    }
}
