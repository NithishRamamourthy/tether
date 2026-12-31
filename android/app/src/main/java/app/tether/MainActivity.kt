package app.tether

import android.content.Context
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.net.wifi.WifiManager
import android.os.Build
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
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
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
        if (intent.getBooleanExtra("pair", false)) Model.screen = Screen.Pair
        light(resources.configuration)
        Model.onRumble = pads::rumble
        Model.onClip = { Clip.look(this, hasWindowFocus(), true) }
        root = FrameLayout(this)
        // A view of its own, because the picture belongs between the landscape and the interface.
        root.addView(ComposeView(this).apply { setContent { Landscape() } })
        root.addView(ComposeView(this).apply { setContent { Interface() } })
        setContentView(root)
    }

    override fun onConfigurationChanged(new: Configuration) {
        super.onConfigurationChanged(new)
        light(new)
    }

    private fun light(now: Configuration) {
        Look.isDark = Model.tv || now.uiMode and Configuration.UI_MODE_NIGHT_MASK != Configuration.UI_MODE_NIGHT_NO
        stage?.invalidate()
        (stage as? PlayView)?.pad?.invalidate()
    }

    override fun onStart() {
        super.onStart()
        Lock.arrive(this)
        // The list of apps would show what is on the PC's screen.
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(!Model.choices.lock || !Lock.isPossible(this))
        hearing.acquire()
    }

    override fun onWindowFocusChanged(focused: Boolean) {
        super.onWindowFocusChanged(focused)
        if (focused) Clip.look(this, true)
    }

    override fun onStop() {
        super.onStop()
        Lock.leave()
        hearing.release()
        if (Model.waking != null) Model.stopWaking()
    }

    override fun onPause() {
        super.onPause()
        // Android no longer tells us about keys that are let go of.
        Core.releaseAll()
        pads.letGo()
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
        if (Lock.closed) {
            // Ends a session, too.
            LaunchedEffect(Unit) {
                Model.screen = Screen.Home
                stageFor(Screen.Home)
                window(Screen.Home, true)
            }
            LockPage { Lock.open(this) }
            return
        }
        val screen = Model.screen
        val stage = stageFor(screen)
        val size = LocalConfiguration.current
        val upright = size.screenHeightDp > size.screenWidthDp
        LaunchedEffect(screen, Model.game, upright, Model.typing, Look.isDark, Sky.scene.asleep) { window(screen, upright) }
        // The user swiped them in, perhaps for the back button. They go again by themselves.
        val shown = WindowInsets.statusBars.getTop(LocalDensity.current) > 0
        LaunchedEffect(shown) {
            if (shown) {
                delay(4000)
                window(Model.screen, upright)
            }
        }
        val route = Model.route
        val playing = screen is Screen.Play
        val touchpad = pads.touchpad && playing && (route == Route.DESKTOP || route == Route.GAME)
        LaunchedEffect(route) { pads.changed() }
        LaunchedEffect(touchpad, stage) { (stage as? PlayView)?.capture(touchpad) }
        val brand = pads.brand
        when (screen) {
            Screen.Home -> if (Model.tv) TvHome(brand, pads.names.size) else Home()
            Screen.Steam -> SteamPage(brand)
            Screen.Pair -> PairPage(brand)
            Screen.Settings -> SettingsPage(brand)
            Screen.Controller -> ControllerPage(brand, pads.names)
            Screen.MoveButtons -> MoveOverlay(stage as PadView) { Model.screen = Screen.Settings }
            Screen.Others -> OthersPage(brand)
            is Screen.Remote -> RemotePage(screen.tv)
            is Screen.Panel -> PanelScreen(screen.pc)
            is Screen.Play -> PlayOverlay(screen.pc, stage as PlayView, pads.any, brand, pads::guide, ::leave)
        }
        Box(Modifier.fillMaxSize(), Alignment.BottomCenter) { BoardView(brand, Modifier) }
    }

    private fun stageFor(screen: Screen): View? {
        if (screen != stageOf) setStage(screen)
        return stage
    }

    private fun setStage(screen: Screen) {
        val old = stage
        stageOf = screen
        stage = when (screen) {
            is Screen.Play -> PlayView(this, screen.pc, fastest()).apply {
                onFrame = pads::tick
                onClick = pads::click
            }
            Screen.MoveButtons -> PadView(this) { _, _ -> }.apply { editing = true }
            else -> null
        }
        old?.let(root::removeView)
        stage?.let { root.addView(it, 1) }
    }

    private fun leave() {
        val play = stage as? PlayView ?: return
        play.leave { Model.screen = Model.before }
    }

    /** How the window behaves on each screen. */
    private fun window(screen: Screen, upright: Boolean) {
        val playing = screen is Screen.Play
        val panel = screen is Screen.Panel
        val sideways = screen == Screen.MoveButtons || playing && Model.game
        val phone = !Model.tv && resources.configuration.smallestScreenWidthDp < 600 &&
            packageManager.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN)
        requestedOrientation = when {
            // It may stand beside the PC while the rotation is locked for the hand.
            panel -> ActivityInfo.SCREEN_ORIENTATION_SENSOR
            sideways -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            // With its rotation locked, a phone would stay sideways after a game.
            phone && !playing -> ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            else -> ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
        val bars = WindowCompat.getInsetsController(window, root)
        bars.isAppearanceLightStatusBars = !Look.isDark && !Sky.scene.asleep
        bars.isAppearanceLightNavigationBars = !Look.isDark
        // The other behaviour ignores the back gesture while the bars are hidden.
        bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_DEFAULT
        // Upright there is room for them, and typing needs a way out that everyone knows.
        if (sideways && !Model.typing || (playing || panel) && !upright && !Model.typing) {
            bars.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            bars.show(WindowInsetsCompat.Type.systemBars())
        }
        if (playing || panel || screen is Screen.Remote) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
        if (playing && !quick.isHeld) quick.acquire()
        if (!playing && quick.isHeld) quick.release()
        window.attributes = window.attributes.apply {
            // The game mode of TVs, which leaves out what makes pictures late.
            if (Build.VERSION.SDK_INT >= 30) preferMinimalPostProcessing = playing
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
        when (val button = pads.key(event)) {
            null -> Unit
            0 -> return true
            else -> return menu(button, event)
        }
        val typed = event.device?.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC
        if (Board.open && !typed) {
            val down = event.action == KeyEvent.ACTION_DOWN
            when (event.keyCode) {
                KeyEvent.KEYCODE_DPAD_UP -> if (down) Board.move(0, -1)
                KeyEvent.KEYCODE_DPAD_DOWN -> if (down) Board.move(0, 1)
                KeyEvent.KEYCODE_DPAD_LEFT -> if (down) Board.move(-1, 0)
                KeyEvent.KEYCODE_DPAD_RIGHT -> if (down) Board.move(1, 0)
                KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER ->
                    if (down && event.repeatCount == 0) Board.press(Board.rows[Board.row][Board.column])
                else -> return super.dispatchKeyEvent(event)
            }
            return true
        }
        if (stage !is PlayView || Model.panel) return super.dispatchKeyEvent(event)
        if (!typed) {
            if (pads.remote(event)) return true
            if (event.keyCode == KeyEvent.KEYCODE_MENU) {
                if (event.action == KeyEvent.ACTION_UP) Model.openPanel(true)
                return true
            }
        }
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

    /** A button of a controller while a menu is shown. Compose knows only the keys of a remote. */
    private fun menu(button: Int, event: KeyEvent): Boolean {
        val up = event.action == KeyEvent.ACTION_UP
        when (button) {
            KeyEvent.KEYCODE_BUTTON_A -> return super.dispatchKeyEvent(
                KeyEvent(
                    event.downTime, event.eventTime, event.action, KeyEvent.KEYCODE_DPAD_CENTER,
                    event.repeatCount, 0, event.deviceId, 0, 0, InputDevice.SOURCE_DPAD,
                ),
            )
            KeyEvent.KEYCODE_BUTTON_B -> if (up) onBackPressedDispatcher.onBackPressed()
            KeyEvent.KEYCODE_BUTTON_L1 -> if (up) Model.turn(-1)
            KeyEvent.KEYCODE_BUTTON_R1 -> if (up) Model.turn(1)
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_DPAD_LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT, KeyEvent.KEYCODE_DPAD_CENTER,
            -> return super.dispatchKeyEvent(event)
        }
        return true
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        val pad = event.isFromSource(InputDevice.SOURCE_JOYSTICK)
        if (pad && pads.motion(event)) return true
        return super.dispatchGenericMotionEvent(event)
    }
}
