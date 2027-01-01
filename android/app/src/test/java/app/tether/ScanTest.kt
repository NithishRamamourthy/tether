package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ScanTest {
    /** A code of ours, made by `crates/net/src/ticket.rs`: what it says, and then its squares. */
    private val lines = javaClass.getResource("/code.txt")!!.readText().trim().lines()
    private val rows = lines.drop(1)
    private val scale = 6
    private val border = 40
    private val width = rows.size * scale + 2 * border
    private val stride = width + 24

    /** As a camera gives it: grey, with a few bytes more in each row. */
    private fun picture(turned: Boolean) = ByteArray(stride * width) { i ->
        val (x, y) = (i % stride - border) / scale to (i / stride - border) / scale
        val inside = i % stride >= border && i / stride >= border
        val dark = inside && (if (turned) rows.getOrNull(x)?.getOrNull(rows.size - 1 - y) else rows.getOrNull(y)?.getOrNull(x)) == '#'
        (if (dark) 60 else 190).toByte()
    }

    @Test fun `our codes can be read, however the phone is held`() {
        assertEquals(lines[0], readCode(picture(false), stride, width, width))
        assertEquals(lines[0], readCode(picture(true), stride, width, width))
    }

    @Test fun `a picture without a code says nothing`() {
        assertNull(readCode(ByteArray(640 * 480) { (it * 31 % 251).toByte() }, 640, 640, 480))
        assertNull(readCode(ByteArray(640 * 480), 640, 640, 480))
    }
}
