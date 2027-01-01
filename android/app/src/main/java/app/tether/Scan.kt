package app.tether

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader
import kotlin.math.round
import kotlin.math.sqrt
import androidx.compose.ui.geometry.Size as Area

private val HINTS = mapOf(DecodeHintType.TRY_HARDER to true, DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))

/** What the QR code in this picture says, of which [light] has one byte for each point and [stride] of them for each row. */
fun readCode(light: ByteArray, stride: Int, width: Int, height: Int): String? {
    val source = PlanarYUVLuminanceSource(light, stride, height, 0, 0, width, height, false)
    return try {
        QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source)), HINTS).text
    } catch (_: ReaderException) {
        null
    }
}

/** A picture of [text] for a camera. Dark on light in any case, since not every camera reads it the other way round. */
@Composable
fun Code(text: String, about: String, size: Dp, modifier: Modifier = Modifier) {
    val squares = remember(text) { Core.code(text) } ?: return
    val side = sqrt(squares.size.toFloat()).toInt()
    Canvas(modifier.size(size).semantics { contentDescription = about }) {
        drawRect(Color.White)
        // As much light around it as cameras want. On whole pixels, so that no lines show between the squares.
        fun at(n: Int) = round((n + 4) * this.size.width / (side + 8))
        for (i in squares.indices) if (squares[i] == 1.toByte()) {
            val (x, y) = i % side to i / side
            drawRect(Color.Black, Offset(at(x), at(y)), Area(at(x + 1) - at(x), at(y + 1) - at(y)))
        }
    }
}

fun hasCamera(context: Context) = context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)

/** Scans the code of a PC, or first that of a device without a camera and then the PC's for it. */
@Composable
fun ScanPage(brand: Brand, back: () -> Unit) {
    val context = LocalContext.current
    var may by remember { mutableStateOf(context.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) }
    var request by remember { mutableStateOf("") }
    var wrong by remember { mutableStateOf(false) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { may = it }
    LaunchedEffect(Unit) { if (!may) ask.launch(Manifest.permission.CAMERA) }
    AnyPage("Scan a code", brand, back) {
        if (Model.pairing == Pairing.Passed) {
            Words("That device has the code and pairs with the PC now.")
            Pill("Done", Modifier.fillMaxWidth().padding(top = 20.dp), main = true, onClick = back)
            return@AnyPage
        }
        if (!may) {
            Words("Android has to allow the camera for this. You can also go back and type the code.", color = Look.quiet)
            Pill("Allow the camera", Modifier.fillMaxWidth().padding(top = 20.dp), main = true) { ask.launch(Manifest.permission.CAMERA) }
            return@AnyPage
        }
        Words(
            if (request.isEmpty()) "On the PC, choose \"Show a code\" next to \"Pairing code\", and hold the phone in front of the picture."
            else "Now scan the code of the PC. The device that you scanned first will then be able to control that PC.",
            Modifier.padding(bottom = 14.dp),
            color = Look.quiet,
        )
        if (Model.pairing == Pairing.Busy) return@AnyPage Entry("Pairing", icon = PanelIcons.BUSY) {}
        (Model.pairing as? Pairing.Failed)?.let {
            Words(it.reason, Modifier.padding(bottom = 14.dp), color = Look.bad)
            Pill("Scan again", Modifier.fillMaxWidth(), main = true) { Model.pairing = Pairing.Idle }
            return@AnyPage
        }
        if (wrong) Words("That is another kind of code.", Modifier.padding(bottom = 14.dp), size = 15.sp, color = Look.bad)
        Scanner { text ->
            // The camera may still see the last one.
            if (text == request || Model.pairing != Pairing.Idle) return@Scanner
            when (Core.scanned(request, text)) {
                1 -> {
                    Model.pairing = Pairing.Busy
                    // The other device needs a new one for the next try.
                    request = ""
                    wrong = false
                }
                2 -> {
                    request = text
                    wrong = false
                }
                else -> wrong = true
            }
        }
    }
}

/** What the camera sees. [found] gets the text of each code, again and again while it is in sight. */
@Composable
private fun Scanner(found: (String) -> Unit) {
    val context = LocalContext.current
    val camera = remember { Camera(context) { text -> context.mainExecutor.execute { found(text) } } }
    DisposableEffect(Unit) { onDispose(camera::close) }
    val upright = LocalConfiguration.current.run { screenHeightDp > screenWidthDp }
    val shape = camera.size.run { width.toFloat() / height }
    AndroidView(
        { SurfaceView(it).apply { holder.addCallback(camera) } },
        Modifier.fillMaxWidth().aspectRatio(if (upright) 1 / shape else shape).semantics { contentDescription = "What the camera sees" },
    )
}

/** Android closes the camera itself if something goes wrong. The picture then stands still, and typing works as ever. */
private class Camera(context: Context, private val found: (String) -> Unit) : SurfaceHolder.Callback {
    private val manager = context.getSystemService(CameraManager::class.java)
    private val id = manager.cameraIdList.run {
        firstOrNull { manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK } ?: firstOrNull()
    }
    val size: Size = id?.let { manager.getCameraCharacteristics(it)[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP] }
        ?.getOutputSizes(ImageFormat.YUV_420_888)
        // Enough for a code across the room, and quick to search.
        ?.filter { it.width <= 1280 }
        ?.maxByOrNull { it.width * it.height }
        ?: Size(640, 480)
    private val thread = HandlerThread("camera").apply { start() }
    private val handler = Handler(thread.looper)
    private val reader = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
    private var device: CameraDevice? = null
    private var closed = false

    init {
        reader.setOnImageAvailableListener({ it.acquireLatestImage()?.use { image ->
            val plane = image.planes[0]
            // The last row may end early.
            val light = ByteArray(plane.rowStride * image.height)
            plane.buffer.run { get(light, 0, minOf(light.size, remaining())) }
            readCode(light, plane.rowStride, image.width, image.height)?.let(found)
        } }, handler)
    }

    override fun surfaceCreated(holder: SurfaceHolder) = holder.setFixedSize(size.width, size.height)

    /** The page asks for the permission first. */
    @SuppressLint("MissingPermission")
    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        if (device != null || closed || width != size.width || height != size.height) return
        runCatching {
            manager.openCamera(id ?: return, { handler.post(it) }, object : CameraDevice.StateCallback() {
                override fun onOpened(camera: CameraDevice) {
                    if (closed) return camera.close()
                    device = camera
                    runCatching { begin(camera, holder) }
                }

                override fun onDisconnected(camera: CameraDevice) = camera.close()

                override fun onError(camera: CameraDevice, error: Int) = camera.close()
            })
        }
    }

    private fun begin(camera: CameraDevice, holder: SurfaceHolder) {
        val targets = listOf(holder.surface, reader.surface)
        val request = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            targets.forEach(::addTarget)
            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }.build()
        camera.createCaptureSession(SessionConfiguration(
            SessionConfiguration.SESSION_REGULAR,
            targets.map(::OutputConfiguration),
            { handler.post(it) },
            object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(session: CameraCaptureSession) {
                    runCatching { session.setRepeatingRequest(request, null, handler) }
                }

                override fun onConfigureFailed(session: CameraCaptureSession) = camera.close()
            },
        ))
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        // Back from another app, it opens anew.
        handler.post {
            device?.close()
            device = null
        }
    }

    fun close() {
        handler.post {
            closed = true
            device?.close()
            reader.close()
            thread.quitSafely()
        }
    }
}
