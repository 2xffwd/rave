package se.sensnology.rave.push

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapShader
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Shader
import android.net.Uri
import android.util.Log
import androidx.core.content.FileProvider
import se.sensnology.rave.Prefs
import se.sensnology.rave.core.PushPicture
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.Callable
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/**
 * The pictures a push names (#120): the sender's avatar and a chat picture's thumbnail, fetched
 * from the Rave server right after the push arrived.
 *
 * The payload (end-to-end encrypted, ~2 KB) has no room for images, so it carries short-lived
 * signed paths (`/api/push/img/…`, valid for minutes, only for this user and that one picture)
 * that need no session cookie. They are fetched from the server the app is set up for
 * ([Prefs.origin], https only), both at once, within [BUDGET_MS]; anything slow, missing or not a
 * picture is left out and the notification shows its text alone.
 */
object PushPictures {
    private const val TAG = "RavePush"
    private const val CONNECT_MS = 2500
    private const val READ_MS = 2500

    /** All fetching ends after this. */
    private const val BUDGET_MS = 4500L
    private const val MAX_BYTES = 512 * 1024

    /** Thumbnails kept for the system to read (FileProvider `notif/`), deleted after a day. */
    private const val DIR = "notif"
    private const val KEEP_MS = 24L * 60 * 60 * 1000

    class Fetched(val avatar: Bitmap?, val image: Uri?)

    /** Fetch [avatar] (made round) and [image] (saved for the system); either may be null. */
    fun fetch(context: Context, avatar: String?, image: String?): Fetched {
        val origin = Prefs(context).origin
        val avatarUrl = PushPicture.url(origin, avatar)
        val imageUrl = PushPicture.url(origin, image)
        if (avatarUrl == null && imageUrl == null) return Fetched(null, null)
        val pool = Executors.newFixedThreadPool(2)
        try {
            val a = avatarUrl?.let { url -> pool.submit(Callable { download(url)?.let(::decode)?.let(::round) }) }
            val i = imageUrl?.let { url -> pool.submit(Callable { download(url)?.let { save(context, it) } }) }
            val deadline = System.currentTimeMillis() + BUDGET_MS
            fun <T> wait(f: java.util.concurrent.Future<T>?): T? = try {
                f?.get((deadline - System.currentTimeMillis()).coerceAtLeast(1), TimeUnit.MILLISECONDS)
            } catch (e: Exception) {
                Log.d(TAG, "Notification picture not fetched: ${e.javaClass.simpleName}")
                f?.cancel(true)
                null
            }
            return Fetched(wait(a), wait(i))
        } finally {
            pool.shutdownNow()
        }
    }

    private fun download(url: String): ByteArray? {
        val conn = URL(url).openConnection() as HttpURLConnection
        return try {
            conn.connectTimeout = CONNECT_MS
            conn.readTimeout = READ_MS
            conn.instanceFollowRedirects = false
            conn.useCaches = false
            if (conn.responseCode != 200) return null
            val type = conn.contentType.orEmpty()
            if (!type.startsWith("image/jpeg") && !type.startsWith("image/png")) return null
            conn.inputStream.use { input ->
                val out = java.io.ByteArrayOutputStream()
                val buf = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > MAX_BYTES) return null
                }
                out.toByteArray()
            }
        } finally {
            conn.disconnect()
        }
    }

    private fun decode(bytes: ByteArray): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0 || bounds.outWidth > 1024 || bounds.outHeight > 1024) return null
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
    }

    /** A round crop of [src], as conversation avatars are shown. */
    private fun round(src: Bitmap): Bitmap {
        val side = minOf(src.width, src.height)
        val out = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            shader = BitmapShader(src, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply {
                setLocalMatrix(android.graphics.Matrix().apply { setTranslate(-(src.width - side) / 2f, -(src.height - side) / 2f) })
            }
        }
        Canvas(out).drawCircle(side / 2f, side / 2f, side / 2f, paint)
        return out
    }

    /**
     * A thumbnail as a file the system UI may read (MessagingStyle shows pictures by URI). Checked
     * to be a picture first; older ones are deleted.
     */
    private fun save(context: Context, bytes: ByteArray): Uri? {
        decode(bytes) ?: return null
        val dir = File(context.cacheDir, DIR).apply { mkdirs() }
        val now = System.currentTimeMillis()
        dir.listFiles()?.filter { now - it.lastModified() > KEEP_MS }?.forEach { it.delete() }
        val file = File(dir, "${now}-${(Math.random() * 1e9).toLong()}.img")
        file.writeBytes(bytes)
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        // The system UI draws the notification.
        context.grantUriPermission("com.android.systemui", uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return uri
    }
}
