package app.tether

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LockTest {
    @Test
    fun `a short look at another app does not lock`() {
        assertTrue(Lock.hasExpired(null, 0))
        assertFalse(Lock.hasExpired(1_000, 1_000 + 299_000))
        assertTrue(Lock.hasExpired(1_000, 1_000 + 301_000))
    }
}
