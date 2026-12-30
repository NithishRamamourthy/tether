package app.tether

import org.junit.Assert.assertEquals
import org.junit.Test

class StylusTest {
    private val quarter = (Math.PI / 2).toFloat()

    @Test
    fun aPenLeansAwayFromWhereItPoints() {
        assertEquals(0 to 0, Stylus.tilts(0f, 1f))
        // It points up, so its end is nearer to the user.
        assertEquals(0 to 45, Stylus.tilts(quarter / 2, 0f))
        // It points to the left, so it leans to the right.
        assertEquals(45 to 0, Stylus.tilts(quarter / 2, -quarter))
    }
}
