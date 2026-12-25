package app.tether

import android.content.Context
import android.content.SharedPreferences
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.text.util.LocalePreferences
import org.json.JSONObject
import java.io.IOException
import java.net.URL
import java.net.URLEncoder
import java.util.Locale
import java.util.concurrent.Executors
import javax.net.ssl.HttpsURLConnection
import kotlin.math.roundToInt

data class City(val name: String, val region: String, val latitude: Double, val longitude: Double)

/** [time] is in seconds since 1970. */
data class Hour(val time: Long, val degrees: Double, val code: Int, val day: Boolean)

/** [offset] is how many seconds the city's clocks are ahead of UTC. */
data class Forecast(val degrees: Double, val code: Int, val day: Boolean, val hours: List<Hour>, val offset: Long) {
    /** The next ones, beginning after [now]. */
    fun next(now: Long, count: Int) = hours.filter { it.time > now }.take(count)
}

/** Degrees Celsius for the eyes of the user. */
fun degrees(celsius: Double, fahrenheit: Boolean) =
    "${(if (fahrenheit) celsius * 9 / 5 + 32 else celsius).roundToInt()}°"

/** The codes of the World Meteorological Organization, as Open-Meteo uses them. */
fun weatherWords(code: Int): String = when (code) {
    0 -> "Clear"
    1 -> "Mostly clear"
    2 -> "Partly cloudy"
    3 -> "Cloudy"
    45, 48 -> "Fog"
    51, 53, 55 -> "Drizzle"
    56, 57, 66, 67 -> "Freezing rain"
    61, 80 -> "Light rain"
    63, 81 -> "Rain"
    65, 82 -> "Heavy rain"
    71, 85 -> "Light snow"
    73, 77 -> "Snow"
    75, 86 -> "Heavy snow"
    95, 96, 99 -> "Thunderstorm"
    else -> ""
}

fun readCities(text: String): List<City> = JSONObject(text).each("results") {
    val region = listOf(it.words("admin1"), it.words("country")).filter(String::isNotEmpty).joinToString(", ")
    City(it.text("name") ?: return@each null, region, it.real("latitude") ?: return@each null, it.real("longitude") ?: return@each null)
}

fun readForecast(text: String): Forecast? {
    val all = JSONObject(text)
    val now = all.optJSONObject("current") ?: return null
    val hours = all.optJSONObject("hourly")
    val times = hours?.optJSONArray("time")
    return Forecast(
        now.real("temperature_2m") ?: return null,
        now.number("weather_code")?.toInt() ?: -1,
        now.number("is_day") != 0L,
        (0 until (times?.length() ?: 0)).mapNotNull { i ->
            fun at(name: String) = (hours!!.optJSONArray(name)?.opt(i) as? Number)?.toDouble()
            Hour(
                at("time")?.toLong() ?: return@mapNotNull null,
                at("temperature_2m") ?: return@mapNotNull null,
                at("weather_code")?.toInt() ?: -1,
                at("is_day") != 0.0,
            )
        },
        all.number("utc_offset_seconds") ?: 0,
    )
}

private fun JSONObject.real(name: String) = (opt(name) as? Number)?.toDouble()?.takeIf(Double::isFinite)

/** From Open-Meteo, which needs no key. Only the city goes there, and only one that the user typed. */
object Weather {
    private val main = Handler(Looper.getMainLooper())
    private val net = Executors.newSingleThreadExecutor { Thread(it, "weather").apply { isDaemon = true } }
    private lateinit var store: SharedPreferences

    var city by mutableStateOf<City?>(null)
        private set
    var forecast by mutableStateOf<Forecast?>(null)
        private set

    /** When the [forecast] arrived, in milliseconds since 1970. */
    var read by mutableStateOf(0L)
        private set

    /** The last try did not work. */
    var failed by mutableStateOf(false)
        private set
    private var tried = 0L
    var fahrenheit = false
        private set

    fun load(context: Context) {
        store = context.getSharedPreferences("weather", Context.MODE_PRIVATE)
        city = store.getString("city", null)?.let { text ->
            runCatching {
                val json = JSONObject(text)
                City(json.getString("name"), json.words("region"), json.getDouble("latitude"), json.getDouble("longitude"))
            }.getOrNull()
        }
        forecast = store.getString("forecast", null)?.let { runCatching { readForecast(it) }.getOrNull() }
        read = store.getLong("read", 0)
    }

    fun choose(new: City) {
        city = new
        forecast = null
        read = 0
        tried = 0
        val json = JSONObject().put("name", new.name).put("region", new.region)
            .put("latitude", new.latitude).put("longitude", new.longitude)
        store.edit().putString("city", json.toString()).remove("forecast").remove("read").apply()
        refresh()
    }

    /** Asks again if it is time. Call it every minute while the weather is on the screen. */
    fun refresh() {
        // The user may have changed it in the settings of Android.
        fahrenheit = LocalePreferences.getTemperatureUnit() == LocalePreferences.TemperatureUnit.FAHRENHEIT
        val city = city ?: return
        val now = System.currentTimeMillis()
        // The clock may have been set back.
        if (now - read in 0 until INTERVAL || now - tried in 0 until RETRY) return
        tried = now
        net.execute {
            // Two digits are about a kilometre. More would tell more than is needed.
            val place = "latitude=%.2f&longitude=%.2f".format(Locale.ROOT, city.latitude, city.longitude)
            val values = "temperature_2m,weather_code,is_day"
            val text = get("https://api.open-meteo.com/v1/forecast?$place&current=$values&hourly=$values&forecast_days=3&timeformat=unixtime&timezone=auto")
            val new = text?.let { runCatching { readForecast(it) }.getOrNull() }
            main.post {
                if (this.city != city) return@post
                failed = new == null
                if (new == null) return@post
                forecast = new
                read = now
                store.edit().putString("forecast", text).putLong("read", now).apply()
            }
        }
    }

    /** Gives null to [done] if it did not work. */
    fun find(name: String, done: (List<City>?) -> Unit) = net.execute {
        val language = Locale.getDefault().language
        val text = get("https://geocoding-api.open-meteo.com/v1/search?count=6&language=$language&name=" + URLEncoder.encode(name, "UTF-8"))
        val cities = text?.let { runCatching { readCities(it) }.getOrNull() }
        main.post { done(cities) }
    }

    private fun get(address: String): String? = try {
        val connection = URL(address).openConnection() as HttpsURLConnection
        connection.connectTimeout = 10_000
        connection.readTimeout = 10_000
        try {
            connection.inputStream.use { input ->
                val bytes = ByteArray(LARGEST + 1)
                var length = 0
                while (length < bytes.size) {
                    val more = input.read(bytes, length, bytes.size - length)
                    if (more < 0) break
                    length += more
                }
                if (length > LARGEST) null else String(bytes, 0, length)
            }
        } finally {
            connection.disconnect()
        }
    } catch (_: IOException) {
        null
    }

    private const val INTERVAL = 30 * 60_000L
    private const val RETRY = 2 * 60_000L
    private const val LARGEST = 100_000
}
