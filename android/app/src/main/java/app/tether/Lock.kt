package app.tether

import android.app.Activity
import android.app.KeyguardManager
import android.content.Context
import android.hardware.biometrics.BiometricManager.Authenticators.BIOMETRIC_WEAK
import android.hardware.biometrics.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import android.hardware.biometrics.BiometricPrompt
import android.os.Build
import android.os.CancellationSignal
import android.os.SystemClock
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Asks for the finger, face or code that unlocks this phone before it shows or controls a PC. So
 * whoever holds the unlocked phone does not hold the PC as well.
 */
object Lock {
    /** Long enough to look something up in another app. */
    private const val AWAY = 5 * 60_000L

    var closed by mutableStateOf(false)
        private set
    private var left: Long? = null
    private var asking = false

    /** A phone without a screen lock has nothing to ask for, and a TV has no owner. */
    fun isPossible(context: Context) =
        !Model.tv && context.getSystemService(KeyguardManager::class.java).isDeviceSecure

    fun hasExpired(left: Long?, now: Long) = left == null || now - left > AWAY

    /** The app comes to the front, for the first time or again. */
    fun arrive(context: Context) {
        if (hasExpired(left, SystemClock.elapsedRealtime()) && Model.choices.lock && isPossible(context)) closed = true
        // Without the screen lock, nobody could open it again.
        if (!isPossible(context)) closed = false
    }

    /** The app is out of sight. */
    fun leave() {
        if (!closed) left = SystemClock.elapsedRealtime()
    }

    fun open(activity: Activity) = ask(activity, "Unlock Tether") {
        closed = false
        left = SystemClock.elapsedRealtime()
    }

    @Suppress("DEPRECATION")
    fun ask(activity: Activity, title: String, then: () -> Unit) {
        if (asking || !isPossible(activity)) return
        asking = true
        val prompt = BiometricPrompt.Builder(activity).setTitle(title).run {
            if (Build.VERSION.SDK_INT >= 30) {
                setAllowedAuthenticators(BIOMETRIC_WEAK or DEVICE_CREDENTIAL)
            } else {
                setDeviceCredentialAllowed(true)
            }
            build()
        }
        val answer = object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult?) {
                asking = false
                then()
            }

            // Also when the user goes back. The page has a button to try again.
            override fun onAuthenticationError(code: Int, words: CharSequence?) {
                asking = false
            }
        }
        prompt.authenticate(CancellationSignal(), activity.mainExecutor, answer)
    }
}

/** All that is seen until the phone knows its owner. */
@Composable
fun LockPage(ask: () -> Unit) {
    LaunchedEffect(Unit) { ask() }
    Column(Modifier.fillMaxSize()) {
        Spacer(Modifier.weight(1f))
        Dock {
            Title("Tether is locked", Modifier.padding(top = 28.dp), size = 26.sp)
            Words("Unlock it as you unlock this phone.", Modifier.padding(top = 6.dp), color = Look.quiet)
            Pill("Unlock", Modifier.fillMaxWidth().padding(24.dp, 22.dp), main = true, onClick = ask)
        }
    }
}
