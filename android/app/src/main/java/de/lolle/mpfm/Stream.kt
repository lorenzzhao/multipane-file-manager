package de.lolle.mpfm

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.ParcelFileDescriptor
import android.os.ProxyFileDescriptorCallback
import android.os.SystemClock
import android.os.storage.StorageManager
import android.provider.OpenableColumns
import android.system.ErrnoException
import android.system.OsConstants
import android.webkit.MimeTypeMap
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * Lets another app (a video or music player) read a file of a network folder while it plays: it gets a
 * file descriptor whose reads, at any position, are answered from the server. Nothing is stored on the phone.
 */
class StreamProvider : ContentProvider() {
    override fun onCreate() = true

    private fun item(uri: Uri): Item = items[uri.pathSegments.firstOrNull()] ?: throw java.io.FileNotFoundException("This file is no longer offered; open it again")

    override fun getType(uri: Uri): String = mime(uri.lastPathSegment ?: "")

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, args: Array<out String>?, order: String?): Cursor {
        val it = item(uri)
        val columns = projection?.toList() ?: listOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        return MatrixCursor(columns.toTypedArray()).apply {
            addRow(columns.map { c -> when (c) { OpenableColumns.DISPLAY_NAME -> Vfs.name(it.path); OpenableColumns.SIZE -> it.size; else -> null } })
        }
    }

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("Read only")
        val item = item(uri)
        val source = try { Smb.reader(item.path) } catch (e: Exception) { throw java.io.FileNotFoundException(Smb.friendly(e)) }
        // a thread per open file: a slow read of one must not hold up another
        val thread = HandlerThread("smb-stream").apply { start() }
        open.incrementAndGet()
        usedAt = SystemClock.elapsedRealtime()
        opened = true
        val callback = object : ProxyFileDescriptorCallback() {
            override fun onGetSize() = item.size

            override fun onRead(offset: Long, size: Int, data: ByteArray): Int {
                var done = 0
                usedAt = SystemClock.elapsedRealtime()
                try {
                    while (done < size) {
                        val n = source.read(data, offset + done, done, size - done)
                        if (n <= 0) break
                        done += n
                    }
                } catch (e: Exception) {
                    throw ErrnoException("read", OsConstants.EIO)
                }
                return done
            }

            override fun onRelease() {
                runCatching { source.close() }
                open.decrementAndGet()
                usedAt = SystemClock.elapsedRealtime()
                thread.quitSafely()
            }
        }
        val storage = context!!.getSystemService(StorageManager::class.java)
        return storage.openProxyFileDescriptor(ParcelFileDescriptor.MODE_READ_ONLY, callback, Handler(thread.looper))
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0

    class Item(val path: String, val size: Long)

    companion object {
        /** Only files offered here can be read, and only by the app the user picked. */
        private val items = ConcurrentHashMap<String, Item>()
        private val open = AtomicInteger()
        /** The last offer, open, read or close. */
        @Volatile private var usedAt = 0L
        /** True once a player has opened the file offered last. */
        @Volatile private var opened = false

        /**
         * True while the service should keep the app alive for a player: while it reads (a paused or
         * finished player that keeps the file open counts for ten minutes), briefly after it closed the
         * file (players close and reopen), and while the user is still picking one.
         */
        fun busy(): Boolean {
            if (usedAt == 0L) return false
            val idle = SystemClock.elapsedRealtime() - usedAt
            return idle < if (open.get() > 0) 10 * 60_000L else if (opened) 15_000L else 2 * 60_000L
        }

        private val main = Handler(android.os.Looper.getMainLooper())

        /**
         * Ends the service once no player needs it. This does not rely on the screen's poll loop, which
         * stands still or is gone while the player is in front.
         */
        private fun watch(context: Context) {
            main.removeCallbacksAndMessages(null)
            main.postDelayed({ if (busy()) watch(context) else if (!Transfers.working) Transfers.sync(context, false) }, 5_000)
        }

        private fun mime(name: String) = MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "*/*"

        /** True for files that players read piece by piece. */
        fun streams(name: String) = mime(name).let { it.startsWith("video/") || it.startsWith("audio/") }

        /** Opens the system's app chooser for the network file. Null when done, else a message. */
        fun view(context: Context, path: String, size: Long): String? = try {
            val name = Vfs.name(path)
            val id = java.util.UUID.randomUUID().toString()
            items[id] = Item(path, size)
            val uri = Uri.Builder().scheme("content").authority("${context.packageName}.stream").appendPath(id).appendPath(name).build()
            val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime(name)).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            usedAt = SystemClock.elapsedRealtime()
            opened = false
            // the app must stay alive in the background while the player reads through it
            Transfers.sync(context, true)
            watch(context.applicationContext)
            context.startActivity(Intent.createChooser(view, name).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            null
        } catch (e: android.content.ActivityNotFoundException) {
            "No app can open ${Vfs.name(path)}"
        } catch (e: Exception) {
            "Cannot open ${Vfs.name(path)}: ${e.message}"
        }
    }
}
