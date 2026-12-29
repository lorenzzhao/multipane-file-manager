package de.lolle.mpfm

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.webkit.MimeTypeMap
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import java.io.File

/** Keeps the process alive (foreground service) while the core queue has running tasks. */
class TransferService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel("transfers", "File operations", NotificationManager.IMPORTANCE_LOW))
        val n = Notification.Builder(this, "transfers")
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("Multipane File Manager")
            .setContentText("Transferring or playing files")
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC) else startForeground(1, n)
        return START_NOT_STICKY
    }

    /** Android 15 and newer end a data-sync service after 6 hours a day; without this the app would crash. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        // `Transfers.running` stays true until the work is done, so the service is not started again (and refused) for the same work.
        stopSelf()
    }
}

object Transfers {
    private var running = false
    /** True while file jobs run (kept current by the controller's poll), so a finished stream does not end their service. */
    var working = false

    fun sync(context: Context, on: Boolean) {
        val intent = Intent(context, TransferService::class.java)
        try {
            if (on && !running) { ContextCompat.startForegroundService(context, intent); running = true }
            else if (!on && running) { context.stopService(intent); running = false }
        } catch (e: Exception) {
            running = false // the system refuses a start from the background; the app itself keeps working
        }
    }
}

/** Hands files to other apps through the system (open with, share). */
object OpenFile {
    private fun uri(context: Context, f: File) = FileProvider.getUriForFile(context, "${context.packageName}.files", f)

    private fun mime(f: File) = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase()) ?: "*/*"

    /**
     * Starts the app for `view`. The system asks "Just once / Always" when several apps fit, and uses the remembered app after "Always".
     * `choose` always shows the app list ("Open with…"). So does an unknown file type, because "Always" would then apply to every kind of file.
     */
    fun start(context: Context, view: Intent, name: String, choose: Boolean) {
        // On the file's own intent, so the flags also reach the app when it is picked from a list: the app runs in its one own task,
        // and a new file replaces the one it shows instead of adding another instance on top.
        view.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        val ask = choose || view.type == "*/*"
        context.startActivity((if (ask) Intent.createChooser(view, name) else view).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    /** Null when an app opened the file, else a message. */
    fun view(context: Context, f: File, choose: Boolean = false): String? = if (!choose && f.extension.equals("apk", true)) installApk(context, f) else try {
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri(context, f), mime(f))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        start(context, view, f.name, choose)
        null
    } catch (e: android.content.ActivityNotFoundException) {
        "No app can open ${f.name}"
    } catch (e: Exception) {
        "Cannot open ${f.name}: ${e.message}"
    }

    /** An APK goes straight to the system installer; the app first needs the "install unknown apps" permission. */
    private fun installApk(context: Context, f: File): String? {
        if (!BuildConfig.INSTALL_APPS) return "The Google Play version of this app cannot install apps."
        if (Build.VERSION.SDK_INT >= 26 && !context.packageManager.canRequestPackageInstalls()) {
            context.startActivity(
                Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, android.net.Uri.parse("package:${context.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
            return "Allow \"Install unknown apps\" for Multipane File Manager, then tap the APK again"
        }
        return try {
            val i = Intent(Intent.ACTION_VIEW).setDataAndType(uri(context, f), "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            context.startActivity(i)
            null
        } catch (e: Exception) {
            "Cannot install ${f.name}: ${e.message}"
        }
    }

    fun share(context: Context, files: List<File>): String? = try {
        val uris = ArrayList(files.map { uri(context, it) })
        val i = if (uris.size == 1) Intent(Intent.ACTION_SEND).putExtra(Intent.EXTRA_STREAM, uris[0]).setType(mime(files[0]))
        else Intent(Intent.ACTION_SEND_MULTIPLE).putParcelableArrayListExtra(Intent.EXTRA_STREAM, uris).setType("*/*")
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        context.startActivity(Intent.createChooser(i, "Share").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        null
    } catch (e: Exception) {
        "Cannot share"
    }
}
