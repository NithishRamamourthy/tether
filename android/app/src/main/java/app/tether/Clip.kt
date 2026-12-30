package app.tether

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.widget.Toast
import androidx.core.content.FileProvider
import java.io.File
import java.util.concurrent.Executors

/** What can be known about a copy without reading it. Android tells the user whenever an app reads one. */
class Clipping(val time: Long, val own: Boolean, val secret: Boolean) {
    /** Whether it goes to the PC. [sent] is the time of the last one that did, and [arrived] of the last one from a PC. */
    fun mayGo(sent: Long, arrived: Long, now: Long) =
        !own && !secret && time != sent && (time == 0L || time > arrived && now - time < Clip.OLD)
}

/** Larger pictures are made smaller. A camera's fits. */
private const val MAX_PIXELS = 25_000_000L

/** By how much both sides of a picture are divided to make it fit. */
fun sample(width: Int, height: Int): Int {
    var by = 1
    while ((width / by).toLong() * (height / by) > MAX_PIXELS) by++
    return by
}

/**
 * The clipboard of this device, which the PC shares while its screen is shown here. For the main thread,
 * unless it says otherwise.
 */
object Clip {
    /** Older copies stay here: the PC may have a newer one, and nobody expects them there. */
    const val OLD = 10 * 60_000L

    /** The largest that a PC sends, so that a small file cannot take all memory of whoever pastes it. */
    private const val MAX_ARRIVING = 100_000_000L
    private const val KEEP = 2
    private const val OWN = "app.tether.own"

    /** Pictures that other apps may read, if they were pasted there. See `clip_paths.xml`. */
    private const val SHARED = "clip"
    private const val ARRIVING = "clip-arriving"

    private val main = Handler(Looper.getMainLooper())

    /** One at a time, because a picture takes memory. */
    private val worker by lazy { Executors.newSingleThreadExecutor() }
    private var arrivedAt = 0L

    /** The PC takes part now. */
    var on = false

    /** Where Rust puts pictures from the PC, or nothing if the clipboard is not shared. */
    fun folder(context: Context): String {
        on = false
        if (!Model.choices.clip || Model.tv) return ""
        for (name in listOf(SHARED, ARRIVING)) File(context.cacheDir, name).mkdirs()
        return File(context.cacheDir, ARRIVING).path
    }

    private fun manager(context: Context) = context.getSystemService(ClipboardManager::class.java)

    /**
     * Sends what was copied here, if it is new. Android lets only the app with the focus see it. A
     * [first] time the PC waits for an answer, even if there is nothing.
     */
    fun look(context: Context, focused: Boolean, first: Boolean = false) {
        if (first) on = true
        if (!on) return
        if (!(focused && send(context.applicationContext)) && first) Core.copyText("")
    }

    /** Returns whether something will go. */
    private fun send(context: Context): Boolean {
        val manager = manager(context)
        val about = manager.primaryClipDescription ?: return false
        val extras = about.extras
        val own = extras?.getBoolean(OWN) == true
        val secret = extras?.getBoolean(ClipDescription.EXTRA_IS_SENSITIVE) == true
        val clipping = Clipping(about.timestamp, own, secret)
        if (!clipping.mayGo(Model.choices.sentClip, arrivedAt, System.currentTimeMillis())) return false
        val clip = manager.primaryClip?.takeIf { it.itemCount > 0 } ?: return false
        Model.choices.sentClip = about.timestamp
        val item = clip.getItemAt(0)
        val uri = item.uri
        // Another app must not make us read our own files.
        if (uri != null && about.hasMimeType("image/*") && uri.scheme == ContentResolver.SCHEME_CONTENT) {
            worker.execute {
                // Android may have cleared the cache meanwhile.
                val file = File(File(context.cacheDir, ARRIVING).apply { mkdirs() }, "leaving.png")
                // That also leaves out what cameras write into a picture, such as the place.
                val good = toPng(ImageDecoder.createSource(context.contentResolver, uri), file)
                if (good) Core.copyPicture(file.path) else Core.copyText("")
                file.delete()
            }
            return true
        }
        // Some apps copy only formatted text. Android makes plain text of it.
        val text = (item.text ?: item.htmlText?.let { android.text.Html.fromHtml(it, 0) })?.toString()
        if (text.isNullOrEmpty()) return false
        Core.copyText(text)
        return true
    }

    private fun toPng(source: ImageDecoder.Source, to: File) = try {
        val picture = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            decoder.setTargetSampleSize(sample(info.size.width, info.size.height))
        }
        to.outputStream().use { picture.compress(Bitmap.CompressFormat.PNG, 100, it) }
    } catch (_: Exception) {
        false
    } catch (_: OutOfMemoryError) {
        false
    }

    // What was copied on a PC.

    fun arrived(context: Context, text: String) = put(context, ClipData.newPlainText("Tether", text))

    /** [file] is a PNG or BMP, as its name says. */
    fun arrived(context: Context, file: File) = worker.execute {
        val folder = File(context.cacheDir, SHARED).apply { mkdirs() }
        // Each has another name, because apps remember pictures by it.
        val shared = File(folder, "picture-${System.currentTimeMillis()}.png")
        val good = if (file.extension == "png") {
            val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.path, size)
            size.outWidth > 0 && size.outWidth.toLong() * size.outHeight <= MAX_ARRIVING && file.renameTo(shared)
        } else {
            toPng(ImageDecoder.createSource(file), shared)
        }
        if (!good) shared.delete()
        // Someone may still be reading the one before.
        folder.listFiles()?.sortedByDescending(File::getName)?.drop(KEEP)?.forEach(File::delete)
        if (good) main.post {
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.clip", shared)
            put(context, ClipData.newUri(context.contentResolver, "Tether", uri))
        }
    }

    fun tooLong(context: Context) =
        Toast.makeText(context, "The text from the PC is too long for the clipboard of Android.", Toast.LENGTH_LONG).show()

    private fun put(context: Context, clip: ClipData) {
        clip.description.extras = PersistableBundle().apply {
            // Android then does not show the content, which may be a password.
            putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
            putBoolean(OWN, true)
        }
        arrivedAt = System.currentTimeMillis()
        try {
            manager(context).setPrimaryClip(clip)
        } catch (_: RuntimeException) {
            tooLong(context)
        }
    }
}
