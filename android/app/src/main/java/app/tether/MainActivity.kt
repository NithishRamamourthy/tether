package app.tether

import android.content.Context
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Bundle
import android.os.Vibrator
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay

class MainActivity : ComponentActivity() {
    private lateinit var root: FrameLayout
    private lateinit var pads: RealPads

    /** What lies under the interface: the picture, or the buttons that are being moved. */
    private var stage: View? = null
    private var stageOf: Screen? = null
    private lateinit var quick: WifiManager.WifiLock
    private lateinit var hearing: WifiManager.MulticastLock

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        enableEdgeToEdge()
        val wifi = applicationContext.getSystemService(WifiManager::class.java)
        quick = wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "tether:play")
        hearing = wifi.createMulticastLock("tether:discovery")
        @Suppress("DEPRECATION")
        pads = RealPads(this, getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator)
        Model.start(this)
        Model.onRumble = pads::rumble
        root = FrameLayout(this)
        // A view of its own, because the picture belongs between the wallpaper and the interface.
        root.addView(ComposeView(this).apply { setContent { Wallpaper(Modifier.fillMaxSize()) } })
        root.addView(ComposeView(this).apply { setContent { Interface() } })
        setContentView(root)
    }

    override fun onStart() {
        super.onStart()
        hearing.acquire()
    }

    override fun onStop() {
        super.onStop()
        hearing.release()
        if (Model.waking != null) Model.stopWaking()
    }

    override fun onPause() {
        super.onPause()
        // Android no longer tells us about keys that are let go of.
        Core.releaseAll()
        (stage as? PlayView)?.run {
            letGo()
            pad.letGo()
        }
    }

    override fun onDestroy() {
        setStage(Screen.Home)
        pads.close()
        super.onDestroy()
    }

    @Composable
    private fun Interface() {
        val screen = Model.screen
        val stage = stageFor(screen)
        val size = LocalConfiguration.current
        val upright = size.screenHeightDp > size.screenWidthDp
        LaunchedEffect(screen, Model.game, upright, Model.typing) { window(screen, upright) }
        // The user swiped them in, perhaps for the back button. They go again by themselves.
        val shown = WindowInsets.statusBars.getTop(LocalDensity.current) > 0
        LaunchedEffect(shown) {
            if (shown) {
                delay(4000)
                window(Model.screen, upright)
            }
        }
        when (screen) {
            Screen.Home -> Home()
            Screen.Pair -> PairPage()
            Screen.Settings -> SettingsPage()
            Screen.MoveButtons -> MoveOverlay(stage as PadView)
            is Screen.Play -> PlayOverlay(screen.pc, stage as PlayView, pads.any, ::leave)
        }
    }

    private fun stageFor(screen: Screen): View? {
        if (screen != stageOf) setStage(screen)
        return stage
    }

    private fun setStage(screen: Screen) {
        val old = stage
        stageOf = screen
        stage = when (screen) {
            is Screen.Play -> PlayView(this, screen.pc, fastest())
            Screen.MoveButtons -> PadView(this) { _, _ -> }.apply { editing = true }
            else -> null
        }
        old?.let(root::removeView)
        stage?.let { root.addView(it, 1) }
    }

    private fun leave() {
        val play = stage as? PlayView ?: return
        play.leave { Model.screen = Screen.Home }
    }

    /** How the window behaves on each screen. */
    private fun window(screen: Screen, upright: Boolean) {
        val playing = screen is Screen.Play
        val sideways = screen == Screen.MoveButtons || playing && Model.game
        val phone = resources.configuration.smallestScreenWidthDp < 600 &&
            packageManager.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)
        requestedOrientation = when {
            sideways -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            // With its rotation locked, a phone would stay sideways after a game.
            phone && !playing -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            else -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
        val bars = WindowCompat.getInsetsController(window, root)
        bars.isAppearanceLightStatusBars = false
        bars.isAppearanceLightNavigationBars = false
        // The other behaviour ignores the back gesture while the bars are hidden.
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_DEFAULT
        // Upright there is room for them, and typing needs a way out that everyone knows.
        if (sideways && !Model.typing || playing && !upright && !Model.typing) {
            bars.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            bars.show(WindowInsetsCompat.Type.systemBars())
        }
        if (playing) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            if (!quick.isHeld) quick.acquire()
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            if (quick.isHeld) quick.release()
        }
        window.attributes = window.attributes.apply {
            preferredDisplayModeId = if (playing) fastestMode()?.modeId ?: 0 else 0
        }
    }

    @Suppress("DEPRECATION")
    private fun fastestMode() = windowManager.defaultDisplay.run {
        val now = mode
        supportedModes
            .filter { it.physicalWidth == now.physicalWidth && it.physicalHeight == now.physicalHeight }
            .maxByOrNull { it.refreshRate }
    }

    private fun fastest() = Math.round(fastestMode()?.refreshRate ?: 60f)

    // Controllers and keyboards that are connected to this device.

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val play = stage as? PlayView
        if (play == null || Model.panel) return super.dispatchKeyEvent(event)
        if (pads.key(event)) return true
        when (event.keyCode) {
            KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_VOLUME_UP, KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_MUTE, KeyEvent.KEYCODE_POWER,
            -> return super.dispatchKeyEvent(event)
        }
        val key = Keyboard.ofLinux(event.scanCode)
        if (key != null) {
            val down = event.action == KeyEvent.ACTION_DOWN
            Core.key(key.scan, key.extended, down)
            return true
        }
        // Remote controls and test tools know letters, but no places on a keyboard.
        if (event.action == KeyEvent.ACTION_DOWN) {
            when {
                event.keyCode == KeyEvent.KEYCODE_DEL -> Keyboard.press(Keyboard.BACKSPACE)
                event.keyCode == KeyEvent.KEYCODE_ENTER -> Keyboard.type("\n")
                event.unicodeChar > 0 -> Keyboard.type(String(Character.toChars(event.unicodeChar)))
                else -> return super.dispatchKeyEvent(event)
            }
        }
        return true
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        val pad = event.isFromSource(InputDevice.SOURCE_JOYSTICK)
        if (pad && stage is PlayView && !Model.panel && pads.motion(event)) return true
        return super.dispatchGenericMotionEvent(event)
    }
}
