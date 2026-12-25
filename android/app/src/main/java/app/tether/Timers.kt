package app.tether

import android.Manifest
import android.app.AlarmManager
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.Ringtone
import android.media.RingtoneManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject

/** [ends] is on the clock that counts from the start of the device, so that nobody can set it. */
data class Timer(val id: Int, val name: String, val ends: Long) {
    fun left(now: Long) = maxOf(0, ends - now)
}

/** As 3:42, or 1:03:42. A second that has begun counts, so that it shows zero only at the end. */
fun leftWords(milliseconds: Long): String {
    val seconds = (milliseconds + 999) / 1000
    val (h, m, s) = Triple(seconds / 3600, seconds / 60 % 60, seconds % 60)
    return if (h > 0) "%d:%02d:%02d".format(h, m, s) else "%d:%02d".format(m, s)
}

fun saveTimers(timers: List<Timer>, boot: Int): String = JSONObject().put("boot", boot).put(
    "timers",
    JSONArray(timers.map { JSONObject().put("id", it.id).put("name", it.name).put("ends", it.ends) }),
).toString()

/** After a restart of the device its clock begins anew, so timers from before are gone. */
fun loadTimers(text: String, boot: Int): List<Timer> = runCatching {
    val all = JSONObject(text)
    if (all.number("boot") != boot.toLong()) {
        emptyList()
    } else {
        all.each("timers") { Timer(it.number("id")?.toInt() ?: return@each null, it.words("name"), it.number("ends") ?: return@each null) }
    }
}.getOrDefault(emptyList())

/** Timers ring with the app closed: Android keeps the alarm, and a notification makes the sound. */
object Timers {
    const val MOST = 5
    const val LONGEST = 24 * 60
    private const val CHANNEL = "timers"
    private const val RING = "app.tether.RING"
    private const val STOP = "app.tether.STOP"
    private const val ID = "id"

    /** Nobody may be at home. */
    private const val RING_LIMIT = 3 * 60_000L

    private val main = Handler(Looper.getMainLooper())
    private var store: SharedPreferences? = null
    private var boot = 0
    private var bell: Ringtone? = null

    /** Those that run and those that ring, the next one first. */
    var all by mutableStateOf(emptyList<Timer>())
        private set

    /** Also called when Android starts the app only to ring. */
    fun load(context: Context) {
        if (store != null) return
        val opened = context.getSharedPreferences("timers", Context.MODE_PRIVATE)
        store = opened
        boot = Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, 0)
        all = loadTimers(opened.getString("all", null) ?: "", boot)
        val now = SystemClock.elapsedRealtime()
        // Android forgets alarms when it stops an app by force.
        for (timer in all) if (timer.ends > now) schedule(context, timer) else if (now - timer.ends > RING_LIMIT) stop(context, timer.id)
    }

    fun start(context: Context, name: String, minutes: Int) {
        if (all.size >= MOST) return
        val id = (1..MOST).first { id -> all.none { it.id == id } }
        val timer = Timer(id, name, SystemClock.elapsedRealtime() + minutes.coerceIn(1, LONGEST) * 60_000L)
        keep(all + timer)
        schedule(context, timer)
    }

    fun stop(context: Context, id: Int) {
        keep(all.filter { it.id != id })
        context.getSystemService(AlarmManager::class.java).cancel(pending(context, RING, id))
        context.getSystemService(NotificationManager::class.java).cancel(id)
        bell?.stop()
        bell = null
    }

    /** Whether a timer can ring while the app is closed. */
    fun canNotify(context: Context): Boolean {
        val manager = context.getSystemService(NotificationManager::class.java)
        val channel = manager.getNotificationChannel(CHANNEL)
        return manager.areNotificationsEnabled() && channel?.importance != NotificationManager.IMPORTANCE_NONE
    }

    /** Only since Android 13 does an app have to ask. */
    fun mustAsk(context: Context) = Build.VERSION.SDK_INT >= 33 &&
        context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED

    /** Without this, Android may ring a few minutes late to save power. */
    fun isExact(context: Context) =
        Build.VERSION.SDK_INT < 31 || context.getSystemService(AlarmManager::class.java).canScheduleExactAlarms()

    fun scheduleAll(context: Context) {
        val now = SystemClock.elapsedRealtime()
        for (timer in all) if (timer.ends > now) schedule(context, timer)
    }

    private fun keep(timers: List<Timer>) {
        all = timers.sortedBy(Timer::ends)
        store?.edit()?.putString("all", saveTimers(all, boot))?.apply()
    }

    private fun schedule(context: Context, timer: Timer) {
        val manager = context.getSystemService(AlarmManager::class.java)
        val pending = pending(context, RING, timer.id)
        val type = AlarmManager.ELAPSED_REALTIME_WAKEUP
        try {
            if (isExact(context)) {
                manager.setExactAndAllowWhileIdle(type, timer.ends, pending)
            } else {
                manager.setAndAllowWhileIdle(type, timer.ends, pending)
            }
        } catch (_: SecurityException) {
            // The user took the permission back just now.
            manager.setAndAllowWhileIdle(type, timer.ends, pending)
        }
        // While the app is alive it need not wait for Android. The second one to come does nothing.
        val app = context.applicationContext
        main.postDelayed({ ring(app, timer.id) }, timer.left(SystemClock.elapsedRealtime()))
    }

    private val rung = mutableSetOf<Timer>()

    private fun ring(context: Context, id: Int) {
        val timer = all.find { it.id == id } ?: return
        val now = SystemClock.elapsedRealtime()
        if (timer.ends > now + 1000 || !rung.add(timer)) return
        main.postDelayed({ if (timer in all) stop(context, id) }, RING_LIMIT)
        if (!canNotify(context)) {
            // Then it rings only while the app is alive.
            bell?.stop()
            bell = RingtoneManager.getRingtone(context, sound())?.apply {
                audioAttributes = attributes
                isLooping = true
                play()
            }
            return
        }
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Timers", NotificationManager.IMPORTANCE_HIGH).apply {
                setSound(sound(), attributes)
                enableVibration(true)
            },
        )
        val open = PendingIntent.getActivity(
            context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val stop = Notification.Action.Builder(null, "Stop", pending(context, STOP, id)).build()
        val notification = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.timer)
            .setContentTitle(timer.name.ifEmpty { "Timer" })
            .setContentText("Time is up")
            .setCategory(Notification.CATEGORY_ALARM)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setContentIntent(open)
            .setDeleteIntent(pending(context, STOP, id))
            .addAction(stop)
            .setTimeoutAfter(RING_LIMIT)
            .build()
        // It rings until somebody stops it.
        notification.flags = notification.flags or Notification.FLAG_INSISTENT
        manager.notify(id, notification)
    }

    private val attributes: AudioAttributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_ALARM)
        .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
        .build()

    private fun sound() = RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM)

    private fun pending(context: Context, action: String, id: Int): PendingIntent {
        val intent = Intent(context, TimerReceiver::class.java).setAction(action).putExtra(ID, id)
        return PendingIntent.getBroadcast(context, id, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    fun receive(context: Context, intent: Intent) {
        load(context)
        val id = intent.getIntExtra(ID, 0)
        when (intent.action) {
            RING -> ring(context, id)
            STOP -> stop(context, id)
        }
    }
}

/** Only for this app itself: Android sends it what [Timers] has prepared. */
class TimerReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = Timers.receive(context.applicationContext, intent)
}
