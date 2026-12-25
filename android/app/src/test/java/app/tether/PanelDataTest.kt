package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PanelDataTest {
    private fun state(text: String) = (readUpdate(text, 1000) as Update.State).told
    private inline fun <reified T> here(text: String) = (state(text) as Told.Here).value as T

    @Test fun `what is unknown is left out and never zero`() {
        val stats = here<Stats>(
            """{"stats":{"cpu":34,"gpu":null,"memory":{"used":1,"total":0},"disk":{"busy":3,"used":null,"total":2},"network":null}}""",
        )
        assertEquals(34, stats.cpu)
        assertNull(stats.gpu)
        assertNull(stats.gpuTemperature)
        assertNull(stats.memory)
        assertEquals(3, stats.diskBusy)
        assertNull(stats.disk)
        assertNull(stats.down)
    }

    @Test fun `numbers may have a fraction or be out of range`() {
        val stats = here<Stats>("""{"stats":{"cpu":34.6,"gpu":130,"memory":{"used":18,"total":32}}}""")
        assertEquals(35, stats.cpu)
        assertEquals(100, stats.gpu)
        assertEquals(56, stats.memory?.percent)
    }

    @Test fun `a topic can be nothing or forbidden`() {
        assertEquals(Told.Nothing, state("""{"media":null}"""))
        assertEquals(Told.Off, state("""{"volume":{"off":true}}"""))
        assertEquals(Told.Here(emptyList<Game>()), state("""{"games":[]}"""))
        assertEquals(Told.Off, state("""{"games":{"off":true}}"""))
    }

    @Test fun `music goes on by itself but not beyond its end`() {
        val media = here<Media>(
            """{"media":{"player":"a","players":[{"id":"a","name":"Apple Music"}],"title":"T","artist":null,
               "playing":true,"position":5000,"length":9000,"can_seek":true,"picture":null}}""",
        )
        assertEquals("", media.artist)
        assertNull(media.picture)
        assertEquals(6500L, media.positionAt(2500))
        assertEquals(9000L, media.positionAt(99_000))
        assertEquals(5000L, media.copy(playing = false).positionAt(2500))
        assertNull(media.copy(position = null).positionAt(2500))
    }

    @Test fun `volumes games usage and voice are read`() {
        val volume = here<Volume>(
            """{"volume":{"output":null,"apps":[{"id":"x","name":"Discord","percent":80,"muted":true},{"name":"no id"},7],
               "microphone":{"muted":false}}}""",
        )
        assertNull(volume.output)
        assertEquals(listOf(AppLevel("x", "Discord", Level(80, true))), volume.apps)
        assertEquals(false, volume.microphoneMuted)
        assertNull(here<Volume>("""{"volume":{"microphone":null}}""").microphoneMuted)
        val ai = here<Ai>(
            """{"ai":{"claude":{"limits":[{"name":"5 hours","percent":62,"resets":1767000000}],"read":1767000000,"note":null},
               "codex":null,"sessions":[{"name":"Tether","tool":"Claude","state":"waiting"}]}}""",
        )
        assertEquals(Usage(listOf(Limit("5 hours", 62, 1767000000)), 1767000000, null), ai.claude)
        assertNull(ai.codex)
        val discord = here<Discord>(
            """{"discord":{"state":"ready","note":null,"muted":true,"deafened":false,"channel":{"id":"1","name":"Game night",
               "server":"Crew","people":[{"id":"2","name":"Ana","speaking":true,"muted":false,"me":false}]},"channels":[]}}""",
        )
        assertEquals("Ana", discord.channel?.people?.single()?.name)
        assertEquals(true, discord.muted)
    }

    @Test fun `what is null is never told as a fact`() {
        val discord = here<Discord>(
            """{"discord":{"state":"ready","note":"n","muted":null,"channel":{"id":"1","name":"A","server":"",
               "people":[{"id":"2","name":"Ana","speaking":null,"me":false}]},"channels":[{"id":"9","name":"B","people":null}]}}""",
        )
        assertEquals("n", discord.note)
        assertNull(discord.muted)
        assertNull(discord.deafened)
        assertNull(discord.channel!!.people.single().muted)
        assertNull(discord.channel.people.single().speaking)
        assertNull(discord.channels.single().people)
        val stats = here<Stats>("""{"stats":{"cpu":null,"gpu":null,"gpu_temp":null,"disk":{"busy":null,"used":1,"total":2},"network":{"down":null}}}""")
        assertEquals(Stats(null, null, null, null, null, Share(1, 2), null, null), stats)
        val media = here<Media>("""{"media":{"player":"a","title":"T","position":null,"length":null}}""")
        assertNull(media.length)
        assertNull(media.positionAt(5))
        assertEquals("", here<Ai>("""{"ai":{"sessions":[{"name":"T","tool":"Claude","state":null}]}}""").sessions.single().state)
    }

    @Test fun `values within values without end are refused`() {
        for (open in listOf("[", "{\"a\":")) {
            assertNull(readUpdate("{\"stats\":" + open.repeat(100_000), 0))
            assertNull(Arrange.load("{\"pages\":" + open.repeat(100_000)))
        }
    }

    @Test fun `pictures and failures are read and nonsense is not`() {
        assertEquals(Update.Failed("no"), readUpdate("""{"failed":"no"}""", 0))
        assertEquals(Update.Picture("a:b", "QUJD"), readUpdate("""{"picture":{"name":"a:b","data":"QUJD"}}""", 0))
        assertEquals(Update.Picture("a:b", null), readUpdate("""{"picture":{"name":"a:b","data":null}}""", 0))
        for (text in listOf("", "{", "[]", "7", "{\"later\":1}", "{\"picture\":3}")) assertNull(text, readUpdate(text, 0))
        assertEquals(Told.Nothing, state("""{"stats":[1]}"""))
    }

    /** The same words as in the test in `crates/panel/src/message.rs`. */
    @Test fun `requests have the words that the PC knows`() {
        assertEquals("""{"watch":["stats","ai"]}""", Ask.watch(setOf(Topic.AI, Topic.STATS)))
        assertEquals("""{"do":{"media":"toggle"}}""", Ask.media("toggle"))
        assertEquals("""{"do":{"media":{"seek":1500}}}""", Ask.seek(1500))
        assertEquals("""{"do":{"volume":{"output":{"percent":40}}}}""", Ask.output(40))
        assertEquals("""{"do":{"volume":{"app":{"id":"x","percent":40}}}}""", Ask.app("x", 40))
        assertEquals("""{"do":{"volume":{"mute_app":{"id":"x","on":true}}}}""", Ask.muteApp("x", true))
        assertEquals("""{"do":{"volume":{"mute_microphone":true}}}""", Ask.muteMicrophone(true))
        assertEquals("""{"do":{"key":"a1"}}""", Ask.key("a1"))
        assertEquals("""{"do":{"power":"screen_off"}}""", Ask.power("screen_off"))
        assertEquals("""{"do":{"game":"steam:570"}}""", Ask.game("steam:570"))
        assertEquals("""{"do":{"discord":"leave"}}""", Ask.leave())
        assertEquals("""{"do":{"discord":{"mute":true}}}""", Ask.muteMe(true))
        assertEquals("""{"picture":"media:1a2b"}""", Ask.picture("media:1a2b"))
    }

    @Test fun `a slider sends ten a second and always the last`() {
        var time = 0L
        val sent = mutableListOf<Pair<Long, String>>()
        val plans = mutableListOf<Pair<Long, () -> Unit>>()
        val pace = Pace(100, { time }, { after, what -> plans += time + after to what }) { sent += time to it }
        for (i in 0..995) {
            time = i.toLong()
            plans.filter { it.first <= time }.forEach { plans.remove(it); it.second() }
            if (i % 5 == 0) pace.offer("$i")
        }
        time = 2000
        plans.toList().forEach { it.second() }
        assertTrue("${sent.size}", sent.size in 10..11)
        assertTrue(sent.dropLast(1).zipWithNext().all { (a, b) -> b.first - a.first >= 100 })
        assertEquals("995", sent.last().second)
    }
}
