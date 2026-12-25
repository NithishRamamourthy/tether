package app.tether

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.Settings
import android.text.format.DateFormat
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleResumeEffect
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.SimpleTimeZone
import java.util.TimeZone
import kotlin.math.min
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

// The widgets that work without the PC.

/** The time in milliseconds since 1970, new with every minute. */
@Composable
fun minute(): Long {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            now = System.currentTimeMillis()
            delay(60_000 - now % 60_000 + 20)
        }
    }
    // Android sleeps, and the clock with it.
    LifecycleResumeEffect(Unit) {
        now = System.currentTimeMillis()
        onPauseOrDispose {}
    }
    return now
}

private fun clockWords(now: Long, day: Boolean, zone: TimeZone = TimeZone.getDefault()) =
    SimpleDateFormat(if (day) "HH:mm" else "h:mm", Locale.getDefault()).apply { timeZone = zone }.format(Date(now))

/** Keeps the forecast fresh while it is on the screen. */
@Composable
fun forecast(now: Long): Forecast? {
    LaunchedEffect(now, Weather.city) { Weather.refresh() }
    return Weather.forecast
}

@Composable
fun ClockWidget() {
    val now = minute()
    val day = DateFormat.is24HourFormat(LocalContext.current)
    val forecast = forecast(now)
    // The type has room for accents above, which digits do not have.
    Column(Modifier.fillMaxSize().offset(y = (-14).dp)) {
        BoxWithConstraints(Modifier.weight(1f, fill = false)) {
            // The type looks only at the width by itself.
            val high = with(LocalDensity.current) { (maxHeight / 1.25f).toSp().value }
            Big(clockWords(now, day), high.coerceIn(22f, 92f).sp)
        }
        val date = SimpleDateFormat(DateFormat.getBestDateTimePattern(Locale.getDefault(), "EEEEdMMMM"), Locale.getDefault())
        Words(date.format(Date(now)), size = 17.sp, lines = 1)
        val city = Weather.city
        // After a few hours it says nothing about now any more.
        if (forecast != null && city != null && now - Weather.read < 3 * 3600_000L) {
            Row(Modifier.padding(top = 2.dp), Arrangement.spacedBy(6.dp), Alignment.CenterVertically) {
                Icon(PanelIcons.ofWeather(forecast.code, forecast.day), 18.dp)
                val words = weatherWords(forecast.code).lowercase()
                Words("${degrees(forecast.degrees, Weather.fahrenheit)}, $words in ${city.name}", size = 15.sp, lines = 1)
            }
        }
    }
}

@Composable
fun WeatherWidget(lifted: Boolean) {
    val now = minute()
    val forecast = forecast(now)
    val day = DateFormat.is24HourFormat(LocalContext.current)
    val city = Weather.city
    Scrolling {
        if (city == null) {
            Title("Weather", size = 21.sp)
            Reason("Type a city to see its weather. Only the city goes out, to Open-Meteo.", Modifier.padding(top = 4.dp, bottom = 12.dp))
            Pill("Choose a city", Modifier.padding(bottom = 6.dp), small = true) { PanelModel.sheet = Sheet.City }
            return@Scrolling
        }
        val change = Modifier.clickable(null, null, onClickLabel = "Choose another city", role = Role.Button) { PanelModel.sheet = Sheet.City }
        if (forecast == null) {
            Column(change.fillMaxWidth().heightIn(min = 48.dp)) {
                Words(city.name, size = 15.sp, weight = 600)
                Reason(if (Weather.failed) "Open-Meteo cannot be reached. It tries again by itself." else "Asking Open-Meteo.")
            }
            return@Scrolling
        }
        if (!lifted) Row(change.fillMaxWidth().padding(bottom = 14.dp), Arrangement.spacedBy(16.dp), Alignment.CenterVertically) {
            Icon(PanelIcons.ofWeather(forecast.code, forecast.day), 60.dp)
            Column {
                Big(degrees(forecast.degrees, Weather.fahrenheit), 50.sp)
                Words(listOf(weatherWords(forecast.code), city.name).filter(String::isNotEmpty).joinToString(", "), size = 15.sp, color = Look.quiet, lines = 1)
            }
        }
        val zone = remember(forecast) { SimpleTimeZone((forecast.offset * 1000).toInt(), "city") }
        // With large text fewer hours fit side by side.
        val hours = if (LocalDensity.current.fontScale > 1.4f) 3 else 5
        Row(Modifier.fillMaxWidth(), Arrangement.SpaceBetween) {
            for (hour in forecast.next(now / 1000, hours)) {
                val pattern = if (day) "HH:mm" else "h a"
                val time = SimpleDateFormat(pattern, Locale.getDefault()).apply { timeZone = zone }.format(Date(hour.time * 1000))
                Column(Modifier.semantics(mergeDescendants = true) {}, Arrangement.spacedBy(3.dp), Alignment.CenterHorizontally) {
                    Words(time, size = 13.sp, color = Look.quiet, lines = 1)
                    Icon(PanelIcons.ofWeather(hour.code, hour.day), 24.dp)
                    Words(degrees(hour.degrees, Weather.fahrenheit), size = 15.sp, lines = 1)
                }
            }
        }
        val age = "Open-Meteo, " + ageWords(Weather.read, now) + if (Weather.failed) ". It cannot be reached now." else ""
        Row(change.fillMaxWidth().heightIn(min = 48.dp), Arrangement.spacedBy(12.dp), Alignment.CenterVertically) {
            Words(age, Modifier.weight(1f), size = 13.sp, color = Look.quiet)
            if (lifted) Words("Change city", size = 14.sp, weight = 600)
        }
    }
}

/** The time since the start of the device, new with each second of the [timers]. */
@Composable
private fun second(timers: List<Timer>): Long {
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(timers) {
        now = SystemClock.elapsedRealtime()
        while (timers.any { it.ends > now }) {
            // Together with the first of them.
            val next = timers.first { it.ends > now }
            delay((next.ends - now) % 1000 + 5)
            now = SystemClock.elapsedRealtime()
        }
    }
    return now
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TimerWidget() {
    val context = LocalContext.current
    val timers = Timers.all
    val now = second(timers)
    val start = startTimer()
    Scrolling {
        if (timers.isEmpty()) {
            Title("Timer", size = 21.sp)
        }
        timers.forEachIndexed { i, timer ->
            val over = timer.ends <= now
            Row(Modifier.fillMaxWidth().padding(bottom = 6.dp), Arrangement.spacedBy(14.dp), Alignment.CenterVertically) {
                Column(Modifier.weight(1f).semantics(mergeDescendants = true) { if (over) liveRegion = LiveRegionMode.Assertive }) {
                    if (timer.name.isNotEmpty()) Words(timer.name, size = 15.sp, color = Look.quiet, lines = 1)
                    Big(if (over) "Time is up" else leftWords(timer.left(now)), if (i > 0) 28.sp else if (over) 40.sp else 50.sp)
                }
                Pill("Stop", main = over, small = true) { Timers.stop(context, timer.id) }
            }
        }
        if (timers.size < Timers.MOST) {
            FlowRow(Modifier.padding(top = 8.dp, bottom = 6.dp), Arrangement.spacedBy(8.dp), Arrangement.spacedBy(8.dp)) {
                for (minutes in listOf(5, 10, 25)) Pill("$minutes min", small = true) { start("", minutes) }
                Pill("Other", small = true) { PanelModel.sheet = Sheet.NewTimer }
            }
        }
        if (timers.isNotEmpty()) Lateness()
    }
}

/** Starts a timer, and asks for what it needs to ring while the app is closed. */
@Composable
fun startTimer(): (String, Int) -> Unit {
    val context = LocalContext.current
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    return { name, minutes ->
        Timers.start(context, name, minutes)
        if (Timers.mustAsk(context)) ask.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}

/** What could keep a timer from ringing on time, and the way to the setting for it. */
@Composable
private fun Lateness() {
    val context = LocalContext.current
    var looks by remember { mutableIntStateOf(0) }
    LifecycleResumeEffect(Unit) {
        looks++
        Timers.scheduleAll(context)
        onPauseOrDispose {}
    }
    val (words, action) = remember(looks) {
        when {
            !Timers.canNotify(context) ->
                "Notifications are off, so timers ring only while Tether is open. Allow them" to Settings.ACTION_APP_NOTIFICATION_SETTINGS
            Build.VERSION.SDK_INT >= 31 && !Timers.isExact(context) ->
                "While Tether is closed, a timer can ring minutes late. Allow exact alarms" to Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM
            else -> null to ""
        }
    }
    if (words == null) return
    Box(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(null, null, role = Role.Button) {
            val intent = Intent(action).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
            if (action == Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM) intent.data = Uri.parse("package:" + context.packageName)
            runCatching { context.startActivity(intent) }
        },
        Alignment.CenterStart,
    ) { Words(words, size = 13.sp, color = Look.quiet) }
}

@Composable
fun NoteWidget(widget: Widget) {
    Scrolling(
        Modifier.clickable(null, null, onClickLabel = "Change the note", role = Role.Button) { PanelModel.sheet = Sheet.Note(widget.id) },
    ) {
        Title("Note", size = 21.sp)
        if (widget.text.isEmpty()) {
            Reason("Tap to write something.")
        } else {
            Words(widget.text, Modifier.padding(top = 2.dp), size = 17.sp)
        }
    }
}
