package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ZoomTest {
    @Test
    fun `what is under the fingers stays there`() {
        val zoom = Zoom()
        // The picture fills a room of 1000 by 500. The fingers are at 750, 250.
        zoom.pinch(2f, 0.75f, 0.5f, 250f, 0f, 1000f, 500f)
        assertEquals(750f, zoom.left(0f, 1000f, 1000f) + 0.75f * 2000, 0.5f)
        assertEquals(250f, zoom.top(0f, 500f, 500f) + 0.5f * 1000, 0.5f)
    }

    @Test
    fun `there is never a gap at an edge`() {
        val zoom = Zoom()
        zoom.pinch(3f, 0f, 0f, 400f, 200f, 1000f, 500f)
        assertEquals(0f, zoom.left(0f, 1000f, 1000f), 0f)
        assertEquals(0f, zoom.top(0f, 500f, 500f), 0f)
    }

    @Test
    fun `it goes back to the whole picture and no further`() {
        val zoom = Zoom()
        zoom.pinch(4f, 0.2f, 0.2f, 0f, 0f, 1000f, 500f)
        assertTrue(zoom.on)
        zoom.pinch(0.01f, 0.2f, 0.2f, 0f, 0f, 1000f, 500f)
        assertFalse(zoom.on)
        assertEquals(100f, zoom.left(0f, 1200f, 1000f), 0f)
    }

    @Test
    fun `the pointer is kept in sight`() {
        val zoom = Zoom()
        zoom.pinch(4f, 0.5f, 0.5f, 0f, 0f, 1000f, 500f)
        assertFalse(zoom.follow(0.52f, 0.5f, 0.25f, 0.25f))
        assertTrue(zoom.follow(1f, 0.5f, 0.25f, 0.25f))
        assertEquals(-3000f, zoom.left(0f, 1000f, 1000f), 0.5f)
    }
}
