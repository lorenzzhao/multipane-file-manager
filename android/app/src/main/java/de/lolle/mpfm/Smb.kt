package de.lolle.mpfm

import android.content.Context
import com.hierynomus.msdtyp.AccessMask
import com.hierynomus.mserref.NtStatus
import com.hierynomus.msfscc.FileAttributes
import com.hierynomus.mssmb2.SMB2CreateDisposition
import com.hierynomus.mssmb2.SMB2ShareAccess
import com.hierynomus.smbj.SMBClient
import com.hierynomus.smbj.auth.AuthenticationContext
import com.hierynomus.smbj.connection.Connection
import com.hierynomus.smbj.session.Session
import com.hierynomus.smbj.share.DiskShare
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.util.EnumSet
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue

/** A configured server (the login the user entered). Empty user means guest. */
data class SmbLogin(val host: String, val domain: String, val user: String, val password: String)

/** A parsed `smb://host/share/path` address. */
data class SmbAddress(val host: String, val share: String, val path: String)

fun parseSmbAddress(text: String): SmbAddress? {
    val t = text.trim()
    if (!t.startsWith("smb://", ignoreCase = true)) return null
    val parts = t.substring(6).split('/').filter { it.isNotEmpty() }
    if (parts.isEmpty()) return null
    return SmbAddress(parts[0], parts.getOrElse(1) { "" }, parts.drop(2).joinToString("/"))
}

/**
 * A network folder is a pseudo path `/smb/<host>/<share>/<folder…>` that never exists on disk; the pane code
 * treats it like any folder and this object does the real work over SMB2/3.
 */
object Smb {
    const val PREFIX = "/smb/"
    private class Conn(val client: SMBClient, val connection: Connection, val session: Session)
    // Pictures, listings and transfers use these from several threads.
    private val conns = java.util.concurrent.ConcurrentHashMap<String, Conn>()
    private val shares = java.util.concurrent.ConcurrentHashMap<String, DiskShare>()
    private var cryptoReady = false

    fun isSmb(path: String) = path.startsWith(PREFIX)
    fun pseudo(host: String, share: String, rel: String = "") =
        PREFIX + host + (if (share.isEmpty()) "" else "/" + share + (if (rel.isEmpty()) "" else "/" + rel.trim('/')))

    /** host, share, path inside the share (with `/`). */
    fun split(path: String): Triple<String, String, String> {
        val p = path.removePrefix(PREFIX).split('/', limit = 3)
        return Triple(p[0], p.getOrElse(1) { "" }, p.getOrElse(2) { "" })
    }
    fun isConnected(host: String) = conns[host.lowercase()]?.connection?.isConnected == true
    fun connectedHosts() = conns.filter { it.value.connection.isConnected }.keys.sorted()

    private fun nt(rel: String) = rel.trim('/').replace('/', '\\')

    /** Android's own BouncyCastle lacks what NTLM needs (MD4); use the full one from the app. */
    private fun prepareCrypto() {
        if (cryptoReady) return
        java.security.Security.removeProvider("BC")
        java.security.Security.addProvider(org.bouncycastle.jce.provider.BouncyCastleProvider())
        cryptoReady = true
    }

    /** Blocking: connects and logs in to the server. Returns an error text or null. */
    fun connect(l: SmbLogin): String? = try {
        prepareCrypto()
        val key = l.host.lowercase()
        // Close the old connection without a goodbye: if it is dead, waiting for the answer takes a minute.
        shares.keys.filter { it.startsWith("$key/") }.forEach { shares.remove(it) }
        conns.remove(key)?.let { runCatching { it.connection.close(true) } }
        val client = SMBClient()
        val connection = client.connect(l.host)
        val auth = if (l.user.isEmpty()) AuthenticationContext.guest()
        else AuthenticationContext(l.user, l.password.toCharArray(), l.domain)
        conns[key] = Conn(client, connection, connection.authenticate(auth))
        null
    } catch (e: Exception) { friendly(e) }

    /** Blocking: connects with `saved` unless the host is connected already (`force` reconnects anyway, for a connection that went stale). Returns an error text or null. */
    @Synchronized
    fun ensure(saved: SmbLogin, force: Boolean = false): String? = if (!force && isConnected(saved.host)) null else connect(saved)

    /** The connection to `host` as it is now (see `replace`). */
    fun current(host: String): Any? = conns[host.lowercase()]

    /** Blocking: logs in again after `broken` (from `current`) has failed, unless another thread has done so already. Returns an error text or null. */
    @Synchronized
    fun replace(saved: SmbLogin, broken: Any?): String? = ensure(saved, force = current(saved.host) === broken)

    /** True if `e` is the server's answer about the file itself; logging in again would not help. */
    fun isAnswer(e: Throwable) = e is com.hierynomus.mssmb2.SMBApiException && e.status in setOf(
        NtStatus.STATUS_OBJECT_NAME_NOT_FOUND, NtStatus.STATUS_OBJECT_PATH_NOT_FOUND, NtStatus.STATUS_ACCESS_DENIED, NtStatus.STATUS_SHARING_VIOLATION)

    private fun listShares(host: String): List<Entry> {
        val conn = conns[host.lowercase()]?.takeIf { it.connection.isConnected } ?: throw java.io.IOException("Not connected to $host")
        val names = try {
            val svc = com.rapid7.client.dcerpc.mssrvs.ServerService(com.rapid7.client.dcerpc.transport.SMBTransportFactories.SRVSVC.getTransport(conn.session))
            svc.shares0.map { it.netName }
        } catch (e: Exception) { throw java.io.IOException("Cannot list the shares of $host (${friendly(e)}). Type smb://$host/<share> instead.") }
        return names.filter { !it.endsWith("$") }.sortedBy { it.lowercase() }.map { Entry(it, true, 0, 0) }
    }

    fun friendly(e: Throwable): String {
        val m = e.message.orEmpty()
        return when {
            "LOGON_FAILURE" in m || "STATUS_LOGON" in m -> "Wrong user name or password"
            "BAD_NETWORK_NAME" in m -> "No such share on this server"
            "ACCESS_DENIED" in m -> "Access denied"
            "OBJECT_NAME_NOT_FOUND" in m || "OBJECT_PATH_NOT_FOUND" in m -> "Not found"
            e is java.net.UnknownHostException -> "Unknown host: ${e.message}"
            e is java.net.ConnectException || e is java.net.SocketTimeoutException -> "Cannot reach the server"
            "already been closed" in m || e is com.hierynomus.protocol.transport.TransportException -> "The connection to the server was lost"
            m.isNotEmpty() -> m
            else -> e.javaClass.simpleName
        }
    }

    private fun diskShare(path: String): Pair<DiskShare, String> {
        val (h, s, rel) = split(path)
        val key = "${h.lowercase()}/$s"
        shares[key]?.takeIf { it.isConnected }?.let { return it to nt(rel) }
        val conn = conns[h.lowercase()]?.takeIf { it.connection.isConnected } ?: throw java.io.IOException("Not connected to $h")
        val sh = conn.session.connectShare(s) as? DiskShare ?: throw java.io.IOException("$s is not a file share")
        shares[key] = sh
        return sh to nt(rel)
    }

    fun list(path: String): List<Entry> {
        if (split(path).second.isEmpty()) return listShares(split(path).first)
        val (sh, rel) = diskShare(path)
        return sh.list(rel).filter { it.fileName != "." && it.fileName != ".." }.map {
            val dir = (it.fileAttributes and FileAttributes.FILE_ATTRIBUTE_DIRECTORY.value) != 0L
            Entry(it.fileName, dir, if (dir) 0 else it.endOfFile, it.changeTime.toEpochMillis() / 1000)
        }
    }

    fun isDir(path: String): Boolean { if (split(path).second.isEmpty()) return true; val (sh, rel) = diskShare(path); return rel.isEmpty() || sh.folderExists(rel) }
    fun exists(path: String): Boolean { if (split(path).second.isEmpty()) return true; val (sh, rel) = diskShare(path); return rel.isEmpty() || sh.folderExists(rel) || sh.fileExists(rel) }
    fun size(path: String): Long { val (sh, rel) = diskShare(path); return sh.getFileInformation(rel).standardInformation.endOfFile }
    fun mkdir(path: String) { val (sh, rel) = diskShare(path); sh.mkdir(rel) }
    fun deleteTree(path: String) {
        val (sh, rel) = diskShare(path)
        if (sh.folderExists(rel)) sh.rmdir(rel, true) else sh.rm(rel)
    }
    fun rename(path: String, newName: String) {
        val (sh, rel) = diskShare(path)
        val parent = rel.substringBeforeLast('\\', "")
        val target = if (parent.isEmpty()) newName else "$parent\\$newName"
        val isDir = sh.folderExists(rel)
        val f: com.hierynomus.smbj.share.DiskEntry =
            if (isDir) sh.openDirectory(rel, EnumSet.of(AccessMask.GENERIC_ALL), null, SMB2ShareAccess.ALL, SMB2CreateDisposition.FILE_OPEN, null)
            else sh.openFile(rel, EnumSet.of(AccessMask.GENERIC_ALL), null, SMB2ShareAccess.ALL, SMB2CreateDisposition.FILE_OPEN, null)
        f.use { it.rename(target) }
    }

    fun input(path: String): InputStream {
        val (sh, rel) = diskShare(path)
        val f = sh.openFile(rel, EnumSet.of(AccessMask.GENERIC_READ), null, SMB2ShareAccess.ALL, SMB2CreateDisposition.FILE_OPEN, null)
        val s = f.inputStream
        return object : InputStream() {
            override fun read() = s.read()
            override fun read(b: ByteArray, o: Int, n: Int) = s.read(b, o, n)
            override fun close() { runCatching { s.close() }; runCatching { f.close() } }
        }
    }

    /** A network file opened for reading at any position (streaming). */
    class Reader(private val file: com.hierynomus.smbj.share.File) : java.io.Closeable {
        /** Fills up to `count` bytes of `into` from `offset` on; returns the number read, or -1 at the end. */
        fun read(into: ByteArray, position: Long, offset: Int, count: Int) = file.read(into, position, offset, count)
        override fun close() { file.close() }
    }

    fun reader(path: String): Reader {
        val (sh, rel) = diskShare(path)
        return Reader(sh.openFile(rel, EnumSet.of(AccessMask.GENERIC_READ), null, SMB2ShareAccess.ALL, SMB2CreateDisposition.FILE_OPEN, null))
    }

    fun output(path: String): OutputStream {
        val (sh, rel) = diskShare(path)
        val f = sh.openFile(rel, EnumSet.of(AccessMask.GENERIC_WRITE), null, SMB2ShareAccess.ALL, SMB2CreateDisposition.FILE_OVERWRITE_IF, null)
        val s = f.outputStream
        return object : OutputStream() {
            override fun write(b: Int) = s.write(b)
            override fun write(b: ByteArray, o: Int, n: Int) = s.write(b, o, n)
            override fun flush() = s.flush()
            override fun close() { runCatching { s.close() }; runCatching { f.close() } }
        }
    }

    fun disconnectAll() {
        shares.values.forEach { runCatching { it.close() } }; shares.clear()
        conns.values.forEach { runCatching { it.connection.close() } }; conns.clear()
    }

    // ---- configured servers ----------------------------------------------------------------------------
    private fun prefs(c: Context) = c.getSharedPreferences("smb", Context.MODE_PRIVATE)

    /** Saved servers; the password is encrypted with a key that never leaves the Android Keystore. */
    fun loadServers(c: Context): List<SmbLogin> =
        prefs(c).getString("servers", "").orEmpty().lines().filter { it.isNotBlank() }.mapNotNull {
            val f = it.split('\t')
            if (f.size < 4) null else SmbLogin(f[0], f[2], f[1], if (f[3].isEmpty()) "" else Secret.decrypt(f[3]))
        }

    fun saveServers(c: Context, list: List<SmbLogin>) {
        prefs(c).edit().putString("servers", list.joinToString("\n") {
            listOf(it.host, it.user, it.domain, if (it.password.isEmpty()) "" else Secret.encrypt(it.password)).joinToString("\t")
        }).apply()
    }
}

private object Secret {
    private const val ALIAS = "mpfm-smb"
    private fun key(): javax.crypto.SecretKey {
        val ks = java.security.KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? javax.crypto.SecretKey)?.let { return it }
        val g = javax.crypto.KeyGenerator.getInstance(android.security.keystore.KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        g.init(android.security.keystore.KeyGenParameterSpec.Builder(ALIAS,
            android.security.keystore.KeyProperties.PURPOSE_ENCRYPT or android.security.keystore.KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(android.security.keystore.KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(android.security.keystore.KeyProperties.ENCRYPTION_PADDING_NONE).build())
        return g.generateKey()
    }
    fun encrypt(plain: String): String {
        val c = javax.crypto.Cipher.getInstance("AES/GCM/NoPadding"); c.init(javax.crypto.Cipher.ENCRYPT_MODE, key())
        return android.util.Base64.encodeToString(c.iv + c.doFinal(plain.toByteArray()), android.util.Base64.NO_WRAP)
    }
    fun decrypt(text: String): String = try {
        val raw = android.util.Base64.decode(text, android.util.Base64.NO_WRAP)
        val c = javax.crypto.Cipher.getInstance("AES/GCM/NoPadding")
        c.init(javax.crypto.Cipher.DECRYPT_MODE, key(), javax.crypto.spec.GCMParameterSpec(128, raw.copyOfRange(0, 12)))
        String(c.doFinal(raw, 12, raw.size - 12))
    } catch (e: Exception) { "" }
}

/** Progress and cancel flag of a running copy/move/delete that involves network folders. */
class XferJob(val title: String) {
    @Volatile var cancel = false
    /** queued, running, done, failed or cancelled. */
    var state by androidx.compose.runtime.mutableStateOf("queued")
    /** True while the progress popup is hidden; the job goes on in the background. */
    var hidden by androidx.compose.runtime.mutableStateOf(false)
    val active get() = state == "queued" || state == "running"
    var text by androidx.compose.runtime.mutableStateOf("")
    var fraction by androidx.compose.runtime.mutableFloatStateOf(0f)
}

/** File access that treats local files and network folders alike (paths are strings). */
object Vfs {
    fun isDir(p: String) = if (Smb.isSmb(p)) Smb.isDir(p) else File(p).isDirectory
    fun exists(p: String) = if (Smb.isSmb(p)) Smb.exists(p) else File(p).exists()
    fun join(dir: String, name: String) = dir.trimEnd('/') + "/" + name
    fun name(p: String) = p.trimEnd('/').substringAfterLast('/')
    fun children(p: String): List<Pair<String, Boolean>> =
        if (Smb.isSmb(p)) Smb.list(p).map { it.name to it.folder }
        else (File(p).listFiles() ?: emptyArray()).map { it.name to it.isDirectory }
    fun mkdir(p: String) { if (Smb.isSmb(p)) { if (!Smb.isDir(p)) Smb.mkdir(p) } else File(p).mkdirs() }
    fun delete(p: String) { if (Smb.isSmb(p)) Smb.deleteTree(p) else File(p).deleteRecursively() }
    fun input(p: String): InputStream = if (Smb.isSmb(p)) Smb.input(p) else File(p).inputStream()
    fun output(p: String): OutputStream = if (Smb.isSmb(p)) Smb.output(p) else File(p).outputStream()
    fun size(p: String): Long = if (Smb.isSmb(p)) Smb.size(p) else File(p).length()

    /** "name (1).ext" until the name is free in dir. */
    fun uniqueName(dir: String, name: String): String {
        var n = 1
        val stem = name.substringBeforeLast('.', name).let { if (name.startsWith(".") && '.' !in name.drop(1)) name else it }
        val ext = if (stem == name) "" else "." + name.substringAfterLast('.')
        var cand = name
        while (exists(join(dir, cand))) { cand = "$stem ($n)$ext"; n++ }
        return cand
    }

    private fun total(p: String): Long =
        if (isDir(p)) children(p).sumOf { total(join(p, it.first)) } else size(p)

    /** Copies sources into dest with a name-conflict policy (0 skip, 1 overwrite, 2 keep both); `move` deletes afterwards. */
    fun transfer(job: XferJob, sources: List<String>, dest: String, conflict: Int, move: Boolean) {
        val all = sources.sumOf { total(it) }.coerceAtLeast(1)
        var done = 0L
        val buf = ByteArray(128 * 1024)
        fun copy(src: String, dstDir: String): Boolean {
            if (job.cancel) return false
            var name = name(src)
            val target = join(dstDir, name)
            val dir = isDir(src)
            if (exists(target)) {
                when (conflict) {
                    0 -> { done += total(src); return false }
                    2 -> name = uniqueName(dstDir, name)
                    else -> if (!dir) { /* overwrite file below */ }
                }
            }
            val dst = join(dstDir, name)
            job.text = name
            if (dir) {
                mkdir(dst)
                var ok = true
                for ((n, _) in children(src)) if (!copy(join(src, n), dst)) ok = false
                return ok
            }
            input(src).use { i -> output(dst).use { o ->
                while (true) {
                    if (job.cancel) return false
                    val n = i.read(buf); if (n < 0) break
                    o.write(buf, 0, n); done += n
                    job.fraction = (done.toFloat() / all).coerceIn(0f, 1f)
                }
            } }
            return true
        }
        for (s in sources) {
            if (job.cancel) break
            if (name(dest) == name(s) && dest.startsWith(s)) throw java.io.IOException("Cannot copy a folder into itself")
            val ok = copy(s, dest)
            if (move && ok && !job.cancel) delete(s)
        }
    }

    fun deleteAll(job: XferJob, sources: List<String>) {
        for (s in sources) { if (job.cancel) break; job.text = name(s); delete(s) }
    }
}
