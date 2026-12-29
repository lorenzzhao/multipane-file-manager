package de.lolle.mpfm

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.util.LruCache
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.coroutines.coroutineContext

/** What the preview area or a thumbnail shows. */
sealed interface Picture {
    data object Loading : Picture
    data class Ready(val bitmap: Bitmap) : Picture
    data class Failed(val reason: String) : Picture
}

/**
 * Loads pictures for thumbnails and the preview area. Android's decoder needs a real file, so a picture of
 * a network folder is fetched into a temporary file first, which is deleted right after decoding.
 */
object Pictures {
    /** How much of a photo is read to find the small picture that cameras put at its beginning. */
    private const val HEAD = 128 * 1024L
    /** Decoded network pictures, so that scrolling back or tapping again does not fetch them again. */
    private val cache = object : LruCache<String, Bitmap>(48 * 1024 * 1024) {
        override fun sizeOf(key: String, value: Bitmap) = value.byteCount
    }
    /** Thumbnails are fetched two at a time; the preview does not wait for them. */
    private val thumbnails = Semaphore(2)

    private fun folder(context: Context) = File(context.cacheDir, "smb-preview")

    /** Removes what a killed app left behind. */
    fun clean(context: Context) { folder(context).deleteRecursively() }

    /**
     * The picture `path`, at least about `size` pixels large if it has that many. `stamp` changes when the
     * file does. `login` is the saved login for the server of a network path.
     */
    suspend fun load(context: Context, path: String, size: Int, thumbnail: Boolean, stamp: Long, login: SmbLogin?): Picture =
        withContext(Dispatchers.IO) {
            if (nat("is_image", path) != "true") return@withContext Picture.Failed("Not a picture")
            try {
                val bitmap = when {
                    !Smb.isSmb(path) -> decode(File(path), size)
                    else -> {
                        val key = "$size|$stamp|$path"
                        cache.get(key) ?: run {
                            if (thumbnail) thumbnails.withPermit { fetchThumbnail(context, path, size, login) } else fetch(context, path, size, login)
                        }?.also { cache.put(key, it) }
                    }
                }
                bitmap?.let { Picture.Ready(it) } ?: Picture.Failed("This picture cannot be shown")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Picture.Failed(Smb.friendly(e))
            } catch (e: OutOfMemoryError) {
                Picture.Failed("This picture is too large to show")
            }
        }

    private suspend fun fetchThumbnail(context: Context, path: String, size: Int, login: SmbLogin?): Bitmap? =
        withCopy(context, path, HEAD, login) { head ->
            runCatching { ExifInterface(head.path).thumbnail }.getOrNull()
                ?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }?.let { upright(it, head) }
        } ?: fetch(context, path, size, login)

    private suspend fun fetch(context: Context, path: String, size: Int, login: SmbLogin?): Bitmap? =
        withCopy(context, path, Long.MAX_VALUE, login) { decode(it, size) }

    /** Runs `use` on a temporary copy of the first `limit` bytes of the network file `path`. */
    private suspend fun <T> withCopy(context: Context, path: String, limit: Long, login: SmbLogin?, use: (File) -> T): T {
        val copy = File.createTempFile("picture", null, folder(context).apply { mkdirs() })
        try {
            login?.let { l -> Smb.ensure(l)?.let { throw java.io.IOException(it) } }
            val connection = Smb.current(Smb.split(path).first)
            try {
                download(path, copy, limit)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                // The server may have dropped an idle connection (the phone slept): log in again, once.
                if (login == null || Smb.isAnswer(e)) throw e
                Smb.replace(login, connection)?.let { throw java.io.IOException(it) }
                download(path, copy, limit)
            }
            return use(copy)
        } finally {
            copy.delete()
        }
    }

    private suspend fun download(path: String, to: File, limit: Long) {
        val buf = ByteArray(128 * 1024)
        var left = limit
        Smb.input(path).use { i -> to.outputStream().use { o ->
            while (left > 0) {
                coroutineContext.ensureActive() // scrolled away or another picture was tapped
                val n = i.read(buf, 0, minOf(left, buf.size.toLong()).toInt())
                if (n < 0) break
                o.write(buf, 0, n)
                left -= n
            }
        } }
    }

    private fun decode(file: File, size: Int): Bitmap? {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, o)
        var sample = 1
        while (o.outWidth / (sample * 2) >= size * 2 && o.outHeight / (sample * 2) >= size * 2) sample *= 2
        return BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })?.let { upright(it, file) }
    }

    /** Honours the camera's EXIF rotation, otherwise photos come out sideways or upside down. */
    private fun upright(raw: Bitmap, file: File): Bitmap {
        val deg = try {
            when (ExifInterface(file.path).getAttributeInt(ExifInterface.TAG_ORIENTATION, 1)) {
                3 -> 180f; 6 -> 90f; 8 -> 270f; else -> 0f
            }
        } catch (e: Exception) { 0f }
        return if (deg == 0f) raw else Bitmap.createBitmap(raw, 0, 0, raw.width, raw.height, Matrix().apply { postRotate(deg) }, true)
    }
}
