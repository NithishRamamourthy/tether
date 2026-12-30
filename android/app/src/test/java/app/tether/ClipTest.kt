package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ClipTest {
    private val now = 100 * 60_000L

    private fun goes(time: Long, own: Boolean = false, secret: Boolean = false, sent: Long = -1, arrived: Long = 0) =
        Clipping(time, own, secret).mayGo(sent, arrived, now)

    @Test fun `a fresh copy goes to the PC once`() {
        assertTrue(goes(now - 1000))
        assertFalse(goes(now - 1000, sent = now - 1000))
        assertTrue(goes(now, sent = now - 1000))
    }

    @Test fun `what came from a PC or is secret stays`() {
        assertFalse(goes(now, own = true))
        assertFalse(goes(now, secret = true))
    }

    @Test fun `an old copy does not replace a newer one of the PC`() {
        assertFalse(goes(now - Clip.OLD))
        assertFalse(goes(now - 2000, arrived = now - 1000))
        // Some apps and devices do not say when.
        assertTrue(goes(0, arrived = now))
        assertFalse(goes(0, sent = 0))
    }

    @Test fun `large pictures are made to fit`() {
        assertEquals(1, sample(4000, 3000))
        assertEquals(2, sample(8160, 6120))
        assertEquals(1, sample(0, 0))
        // Must not overflow.
        assertTrue(sample(65_000, 65_000) in 13..14)
    }
}
