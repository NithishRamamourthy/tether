package app.tether

import android.Manifest
import android.app.Activity
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import android.view.Display
import android.view.Surface
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private const val CHANNEL = "showing"
private const val NOTE = 1_020
private const val STOP = "app.tether.STOP_SHOWING"
private const val RATE = 48_000

/**
 * This phone's screen on a PC, for as long as the user wants. Android asks every time, and shows it
 * at the top of the screen. The PC looks at it with the same viewer as at another PC.
 */
class Showing : Service() {
    private val hearing by lazy {
        applicationContext.getSystemService(WifiManager::class.java).createMulticastLock("tether:showing")
    }
    private var recorder: Recorder? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val waiting = begun
        begun = null
        if (waiting == null) {
            // The button in the notification, or Android has begun this anew without a permission.
            stopSelf()
            return START_NOT_STICKY
        }
        val (pc, capture) = waiting
        try {
            // Android wants this first.
            note(pc)
            recorder?.close()
            recorder = Recorder(this, capture)
            running = this
            // So that the PC finds this phone while another app is in front.
            if (!hearing.isHeld) hearing.acquire()
            val screen = screenOf(this)
            Core.showScreen(pc.id, screen.widthPixels, screen.heightPixels)
            to = pc
            Model.announce()
        } catch (error: RuntimeException) {
            // Without the message: nobody could read it.
            Log.w("Tether", "cannot show the screen: ${error.javaClass.simpleName}")
            Model.problem = "Android did not let Tether show the screen."
            stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun note(pc: Pc) {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "While a PC sees this screen", NotificationManager.IMPORTANCE_LOW))
        val immutable = PendingIntent.FLAG_IMMUTABLE
        val stop = PendingIntent.getService(this, 0, Intent(this, Showing::class.java).setAction(STOP), immutable)
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), immutable)
        val note = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.screens)
            .setContentTitle("${pc.name} may see this screen")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
        // Otherwise Android waits ten seconds with it.
        if (Build.VERSION.SDK_INT >= 31) note.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
        startForeground(NOTE, note.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
    }

    override fun onDestroy() {
        Core.hideScreen("")
        recorder?.close()
        recorder = null
        if (hearing.isHeld) hearing.release()
        if (running == this) {
            running = null
            to = null
            watched = false
            Model.announce()
        }
        super.onDestroy()
    }

    companion object {
        /** Who may see it now, and whether that device looks. For the page. */
        var to by mutableStateOf<Pc?>(null)
            private set
        var watched by mutableStateOf(false)
            private set

        private var running: Showing? = null

        /** For [onStartCommand]. Android's permission may not go through an intent of ours. */
        private var begun: Pair<Pc, Intent>? = null

        /** With what Android's question has returned. From an activity that can be seen. */
        fun begin(context: Context, pc: Pc, capture: Intent) {
            begun = pc to capture
            try {
                // Not `startForegroundService`: we can be seen, and Android would end the app if we
                // had to give up before there is a notification.
                context.startService(Intent(context, Showing::class.java))
            } catch (_: IllegalStateException) {
                begun = null
            }
        }

        fun stop() {
            running?.stopSelf()
        }

        /** The news `draw`, `hear` and `watched`, in the words of `shown.rs`. */
        fun take(words: List<String>) {
            val recorder = running?.recorder
            when (words[0]) {
                "watched" -> watched = running != null && words[1] == "yes"
                "hear" -> recorder?.hear()
                "draw" -> {
                    val surface = Core.screenSurface() ?: return
                    if (recorder == null) return surface.release()
                    try {
                        recorder.draw(surface, words[1].toInt(), words[2].toInt())
                    } catch (error: RuntimeException) {
                        Log.w("Tether", "cannot draw: ${error.javaClass.simpleName}")
                        Core.hideScreen("Android does not show the phone's screen to other devices.")
                        stop()
                    }
                }
            }
        }
    }
}

/**
 * Android gives the permission for one recording with one virtual display, so that one is kept until
 * the end, and only gets another surface and size when the phone is turned or the PC comes back.
 */
private class Recorder(private val context: Context, capture: Intent) {
    private val main = Handler(Looper.getMainLooper())
    private val displays = context.getSystemService(DisplayManager::class.java)
    private val projection: MediaProjection =
        context.getSystemService(MediaProjectionManager::class.java).getMediaProjection(Activity.RESULT_OK, capture)
            ?: throw IllegalStateException("no projection")
    private var display: VirtualDisplay? = null
    private var surface: Surface? = null
    private var listening: Listening? = null

    private val callback = object : MediaProjection.Callback() {
        // Also from Android's own sign at the top, or because the phone was locked.
        override fun onStop() = Showing.stop()

        // Knows also the size of a single app, if the user has picked one.
        override fun onCapturedContentResize(width: Int, height: Int) = Core.screenTurned(width, height)
    }

    private val turns = object : DisplayManager.DisplayListener {
        override fun onDisplayAdded(display: Int) = Unit
        override fun onDisplayRemoved(display: Int) = Unit
        override fun onDisplayChanged(display: Int) {
            if (display == Display.DEFAULT_DISPLAY) screenOf(context).let { Core.screenTurned(it.widthPixels, it.heightPixels) }
        }
    }

    init {
        projection.registerCallback(callback, main)
        if (Build.VERSION.SDK_INT < 34) displays.registerDisplayListener(turns, main)
    }

    fun draw(surface: Surface, width: Int, height: Int) {
        val density = screenOf(context).densityDpi
        val before = this.surface
        this.surface = surface
        val display = display
        if (display == null) {
            val flags = DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR
            this.display = projection.createVirtualDisplay("Tether", width, height, density, flags, surface, null, main)
        } else {
            display.resize(width, height, density)
            display.surface = surface
        }
        before?.release()
    }

    /** What the phone plays, of the apps that allow it. Without the permission there is no sound. */
    fun hear() {
        listening?.close()
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) return
        val what = AudioPlaybackCaptureConfiguration.Builder(projection)
            .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
            .addMatchingUsage(AudioAttributes.USAGE_GAME)
            .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
            .build()
        listening = Listening.start(what)
    }

    fun close() {
        listening?.close()
        if (Build.VERSION.SDK_INT < 34) displays.unregisterDisplayListener(turns)
        display?.release()
        projection.unregisterCallback(callback)
        projection.stop()
        surface?.release()
    }
}

/** Reads sound on a thread of its own and gives it to Rust, until it is closed. */
private class Listening(private val record: AudioRecord) {
    @Volatile
    private var on = true

    private val reading = Thread({
        // 10 ms, left and right.
        val piece = ShortArray(RATE / 100 * 2)
        while (on) {
            val count = record.read(piece, 0, piece.size)
            if (count <= 0) break
            Core.screenSound(piece, count)
        }
        record.release()
    }, "listening").apply { start() }

    fun close() {
        on = false
        // Wakes the thread, which releases it.
        runCatching { record.stop() }
    }

    companion object {
        /** Null if Android gives no sound. The picture goes on without it. */
        @android.annotation.SuppressLint("MissingPermission")
        fun start(what: AudioPlaybackCaptureConfiguration): Listening? = try {
            val channels = AudioFormat.CHANNEL_IN_STEREO
            val coding = AudioFormat.ENCODING_PCM_16BIT
            val format = AudioFormat.Builder().setEncoding(coding).setSampleRate(RATE).setChannelMask(channels).build()
            val least = AudioRecord.getMinBufferSize(RATE, channels, coding)
            val record = AudioRecord.Builder()
                .setAudioFormat(format)
                .setBufferSizeInBytes(maxOf(least, 8192))
                .setAudioPlaybackCaptureConfig(what)
                .build()
            if (record.state == AudioRecord.STATE_INITIALIZED) {
                record.startRecording()
                Listening(record)
            } else {
                record.release()
                null
            }
        } catch (_: RuntimeException) {
            // Android refuses for a reason of its own.
            null
        }
    }
}

/** Whom to show the screen to. Part of the settings of a phone. */
@Composable
fun ShowScreen() {
    val context = LocalContext.current
    val to = Showing.to
    if (to != null) {
        val words = if (Showing.watched) "${to.name} sees this screen now" else "Now choose this phone in Tether on ${to.name}, then Control and Start"
        Entry("Shown to ${to.name}", words, Icons.PHONE) { Pill("Stop", small = true, bad = true) { Showing.stop() } }
        return
    }
    var wanted by remember { mutableStateOf<Pc?>(null) }
    val consent = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        val (pc, data) = (wanted ?: return@rememberLauncherForActivityResult) to it.data
        wanted = null
        if (it.resultCode == Activity.RESULT_OK && data != null) Showing.begin(context, pc, data)
    }
    // Without these there is no sound, or no notification, but it works.
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        val projections = context.getSystemService(MediaProjectionManager::class.java)
        // With hands, a click must land where the PC sees it, and that needs the whole screen.
        val whole = Build.VERSION.SDK_INT >= 34 && Hands.running != null
        val question = if (whole) {
            projections.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
        } else {
            projections.createScreenCaptureIntent()
        }
        consent.launch(question)
    }
    Words("A PC can show this phone's screen. Android asks you every time.", Modifier.padding(vertical = 6.dp), size = 14.sp, color = Look.quiet)
    for (pc in Model.pcs) {
        Entry(pc.name, "", Icons.PC) {
            Pill("Show this screen", small = true) {
                wanted = pc
                val notify = if (Build.VERSION.SDK_INT >= 33) arrayOf(Manifest.permission.POST_NOTIFICATIONS) else emptyArray()
                ask.launch(arrayOf(Manifest.permission.RECORD_AUDIO) + notify)
            }
        }
    }
}
