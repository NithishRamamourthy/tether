package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

class PanelLayoutTest {
    private fun check(page: PanelPage) {
        for (hold in Hold.entries) {
            val places = Arrange.places(page, hold)
            assertEquals(page.widgets.count { it.kind != null }, places.size)
            for ((id, place) in places) {
                assertTrue("$id $place", place.x >= 0 && place.y >= 0 && place.x + place.w <= hold.columns)
                for ((other, its) in places) {
                    assertTrue("$id $place meets $other $its", id == other || !place.meets(its))
                }
            }
        }
    }

    @Test fun `the usual pages fit on one screen and need no settling`() {
        for (page in Arrange.usual().pages) {
            check(page)
            assertEquals(page, Arrange.settle(page))
            for (hold in Hold.entries) {
                assertTrue(page.name, Arrange.places(page, hold).values.all { it.bottom <= hold.rows })
            }
        }
    }

    @Test fun `what the headline says leaves its place to the widgets below`() {
        val sound = Arrange.usual().pages.first { it.first?.kind == Kind.MEDIA }
        val places = Arrange.places(sound, Hold.UPRIGHT)
        val song = sound.first!!.id
        val lifted = Arrange.lift(places, song, 2)
        assertEquals(places.getValue(song).h - 2, lifted.getValue(song).h)
        for ((id, place) in places - song) assertEquals(place.copy(y = place.y - 2), lifted[id])
    }

    @Test fun `two widgets of the same size change places`() {
        val desk = Arrange.move(Arrange.usual().pages[0], Hold.SIDEWAYS, "desk-clock", Place(5, 0, 6, 3))
        val places = Arrange.places(desk, Hold.SIDEWAYS)
        // It still overlaps where the clock came from, so it goes down instead.
        assertEquals(Place(5, 0, 6, 3), places["desk-clock"])
        check(desk)
        val swapped = Arrange.move(Arrange.usual().pages[0], Hold.SIDEWAYS, "desk-clock", Place(6, 0, 6, 3))
        assertEquals(Place(0, 0, 6, 3), Arrange.places(swapped, Hold.SIDEWAYS)["desk-media"])
        assertEquals(Place(0, 3, 12, 3), Arrange.places(swapped, Hold.SIDEWAYS)["desk-stats"])
        assertEquals(Place(0, 0, 6, 3), Arrange.places(swapped, Hold.UPRIGHT)["desk-clock"])
    }

    @Test fun `what does not fit elsewhere goes down`() {
        val keys = Arrange.move(Arrange.usual().pages[2], Hold.SIDEWAYS, "keys-keys", Place(0, 1, 12, 4))
        assertEquals(5, Arrange.places(keys, Hold.SIDEWAYS)["keys-power"]?.y)
    }

    @Test fun `any moves keep all widgets apart and on the grid`() {
        val random = Random(7)
        var layout = Arrange.usual()
        repeat(3000) {
            val page = layout.pages.random(random)
            val widget = page.widgets.randomOrNull(random) ?: return@repeat
            val target = Place(random.nextInt(-3, 15), random.nextInt(-3, 70), random.nextInt(0, 15), random.nextInt(0, 20))
            val hold = Hold.entries.random(random)
            val new = when {
                it % 50 == 0 -> Arrange.add(page, Kind.entries.random(random), layout.newId())
                it % 70 == 0 -> Arrange.remove(page, widget.id)
                else -> Arrange.move(page, hold, widget.id, target)
            }
            check(new)
            layout = layout.change(page.id) { new }
        }
    }

    @Test fun `sizes stay large enough`() {
        val desk = Arrange.move(Arrange.usual().pages[0], Hold.UPRIGHT, "desk-stats", Place(2, 9, 1, 1))
        assertEquals(Place(2, 9, 4, 3), Arrange.places(desk, Hold.UPRIGHT)["desk-stats"])
    }

    @Test fun `it survives saving`() {
        var layout = Arrange.usual()
        layout = layout.change("day") { Arrange.add(it, Kind.NOTE, layout.newId()) }
        layout = layout.change("day") { day ->
            day.copy(widgets = day.widgets.map { if (it.id == "day-note") it.copy(text = "Two\nlines \"here\"") else it })
        }
        assertEquals(layout, Arrange.load(Arrange.save(layout)))
    }

    @Test fun `a widget of a newer version is kept and is in nobody's way`() {
        val text = """{"version":9,"pages":[{"id":"a","name":"A","widgets":[
            {"id":"1","kind":"hologram","w":[0,0,12,6],"u":[0,0,6,6],"text":"kept"},
            {"id":"2","kind":"clock","w":[0,0,6,3],"u":[0,0,6,3]}]}]}"""
        val layout = Arrange.load(text)!!
        assertEquals(Place(0, 0, 6, 3), Arrange.places(layout.pages[0], Hold.SIDEWAYS)["2"])
        check(layout.pages[0])
        val again = Arrange.load(Arrange.save(layout))!!
        assertEquals("hologram", again.pages[0].widgets[0].word)
        assertEquals("kept", again.pages[0].widgets[0].text)
    }

    @Test fun `rubbish is repaired or refused`() {
        for (text in listOf("", "nonsense", "[]", "{}", """{"pages":7}""", """{"pages":[]}""", """{"pages":[3,null]}""")) {
            assertNull(text, Arrange.load(text))
        }
        val layout = Arrange.load(
            """{"pages":[{"id":"a","name":"  ","widgets":[
               {"id":"1","kind":"clock","w":[-5,-5,900,0],"u":["x",0,1,1]},
               {"id":"1","kind":"note"},{"kind":"note"},{"id":"3"},"text",
               {"id":"4","kind":"media","w":[0,0,6,3],"u":[0,0,99999999,99999999]}]},
               {"id":"a","name":"twice"},{"id":"b","name":"A name that is far too long for a tab"}]}""",
        )
        assertNotNull(layout)
        assertEquals(listOf("a", "b"), layout!!.pages.map(PanelPage::id))
        assertEquals("Page", layout.pages[0].name)
        assertEquals(Arrange.LONGEST_NAME, layout.pages[1].name.length)
        assertEquals(listOf("1", "4"), layout.pages[0].widgets.map(Widget::id))
        layout.pages.forEach(::check)
    }

    @Test fun `new ids are not in use`() {
        val layout = Layout(listOf(PanelPage("n1", "A", listOf(Widget("n2", "clock")))))
        assertEquals("n3", layout.newId())
    }
}
