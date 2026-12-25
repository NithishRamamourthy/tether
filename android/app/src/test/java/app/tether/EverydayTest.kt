package app.tether

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class EverydayTest {
    @Test fun `a forecast is read and the next hours are found`() {
        val forecast = readForecast(
            """{"utc_offset_seconds":3600,"current":{"time":1000,"temperature_2m":14.4,"weather_code":61,"is_day":0},
               "hourly":{"time":[0,3600,7200],"temperature_2m":[1.0,null,-2.6],"weather_code":[0,1],"is_day":[1,1,0]}}""",
        )!!
        assertEquals(61, forecast.code)
        assertEquals(false, forecast.day)
        assertEquals(listOf(Hour(7200, -2.6, -1, false)), forecast.next(1000, 5))
        assertEquals("14°", degrees(forecast.degrees, false))
        assertEquals("58°", degrees(forecast.degrees, true))
        assertNull(readForecast("{}"))
        assertNull(readForecast("""{"current":{"temperature_2m":null}}"""))
    }

    @Test fun `cities without a place are left out`() {
        val cities = readCities(
            """{"results":[{"name":"Lisbon","admin1":"Lisbon District","country":"Portugal","latitude":38.7,"longitude":-9.1},{"name":"Nowhere"}]}""",
        )
        assertEquals(listOf(City("Lisbon", "Lisbon District, Portugal", 38.7, -9.1)), cities)
        assertEquals(emptyList<City>(), readCities("""{"generationtime_ms":0.5}"""))
    }

    @Test fun `timers survive the app but not a restart of the phone`() {
        val timers = listOf(Timer(1, "Tea", 5000), Timer(2, "", 9000))
        assertEquals(timers, loadTimers(saveTimers(timers, 7), 7))
        assertEquals(emptyList<Timer>(), loadTimers(saveTimers(timers, 7), 8))
        assertEquals(emptyList<Timer>(), loadTimers("rubbish", 7))
    }

    @Test fun `the rest of a timer is shown until its last second ends`() {
        assertEquals("5:00", leftWords(300_000))
        assertEquals("5:00", leftWords(299_001))
        assertEquals("0:01", leftWords(1))
        assertEquals("0:00", leftWords(0))
        assertEquals("1:03:42", leftWords(3_822_000))
    }

    @Test fun `speeds and ages are short words`() {
        assertEquals("0 KB/s", speed(20))
        assertEquals("0.3 MB/s", speed(300_000))
        assertEquals("4.2 MB/s", speed(4_200_000))
        assertEquals("120 MB/s", speed(120_000_000))
        assertEquals("3 minutes ago", ageWords(0, 190_000))
        assertEquals("just now", ageWords(5000, 0))
    }
}
