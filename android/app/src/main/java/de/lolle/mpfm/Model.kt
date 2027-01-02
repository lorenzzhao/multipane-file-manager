package de.lolle.mpfm

import kotlin.concurrent.thread
import android.content.Context
import android.os.StatFs
import android.widget.Toast
import androidx.compose.runtime.*
import java.io.File

/** What an operation needs the user to decide first (name conflicts). */
class PendingOp(val kind: Int, val sources: List<String>, val dest: String, val conflicts: List<String>)

val SORT_NAMES = listOf("Name", "Size", "Modified")

/** A search shown as a tab: the query, the options and how the search is going. The hits are the tab's entries. */
class SearchState(val root: File, showHidden: Boolean) {
    var text by mutableStateOf("")
    /** 0 = names, 1 = contents, 2 = both. */
    var scope by mutableIntStateOf(0)
    var regex by mutableStateOf(false)
    var word by mutableStateOf(false)
    var matchCase by mutableStateOf(false)
    var minSize by mutableStateOf("")
    var maxSize by mutableStateOf("")
    var hidden by mutableStateOf(showHidden)
    var moreOpen by mutableStateOf(false)
    /** Why the regular expression is invalid; the field turns red. */
    var error by mutableStateOf<String?>(null)
    /** idle, running, done, stopped or limit. */
    var state by mutableStateOf("idle")
    /** The bridge's id of the running search (0 = none) and how many hits were taken over. */
    var id = 0L
    var seen = 0
}

class TabState(val id: Long, start: File) {
    var search by mutableStateOf<SearchState?>(null)
    var dir by mutableStateOf(start)
    var sort by mutableIntStateOf(0)
    var desc by mutableStateOf(false)
    var entries by mutableStateOf(listOf<Entry>())
    var selected by mutableStateOf(setOf<String>())
    var filter by mutableStateOf("")
    var filterOpen by mutableStateOf(false)
    var thumbs by mutableStateOf(false)
    var previewPath by mutableStateOf<String?>(null)
    var error by mutableStateOf<String?>(null)
    var histState by mutableStateOf("00")
    var loading by mutableStateOf(false)
    /** Set while the tab shows a read-only copy of an archive: its top folder and where it was opened. */
    var archiveTop by mutableStateOf<File?>(null)
    var archiveOrigin by mutableStateOf<File?>(null)

    val sortKey get() = if (desc) "${SORT_NAMES[sort].lowercase()}:desc" else SORT_NAMES[sort].lowercase()
    fun applySortKey(key: String) {
        val (n, d) = key.removeSuffix(":desc") to key.endsWith(":desc")
        sort = SORT_NAMES.indexOfFirst { it.lowercase() == n }.coerceAtLeast(0)
        desc = d
    }
    val shown get() = if (filter.isEmpty()) entries else entries.filter { it.name.contains(filter, ignoreCase = true) }
}

class PaneState(val index: Int) {
    val tabs = mutableStateListOf<TabState>()
    var current by mutableIntStateOf(0)
    val tab get() = tabs[current.coerceIn(0, tabs.lastIndex)]
}

/** A tab being dragged with the finger: its pane, its caption and the finger's place in the window. */
data class TabDrag(val pane: Int, val caption: String, val at: androidx.compose.ui.geometry.Offset)

/** All state and actions of the app; the composables only show it. */
class Controller(val context: Context, val root: File, val archiveCache: File) {
    /** Storage volumes: the internal storage first, then every mounted SD card or USB drive under /storage. */
    var volumes by mutableStateOf(listOf("Internal storage" to root))
    fun scanVolumes() {
        val found = linkedSetOf<File>()
        try {
            val sm = context.getSystemService(android.os.storage.StorageManager::class.java)
            for (v in sm.storageVolumes) {
                if (v.isPrimary || v.state != android.os.Environment.MEDIA_MOUNTED) continue
                val dir = if (android.os.Build.VERSION.SDK_INT >= 30) v.directory
                else v.javaClass.getMethod("getPath").invoke(v)?.let { File(it as String) }
                if (dir != null) found.add(dir)
            }
        } catch (e: Exception) { /* fall back to the folder scan below */ }
        (File("/storage").listFiles() ?: emptyArray())
            .filter { it.name != "emulated" && it.name != "self" && it.isDirectory && it.canRead() }
            .forEach { f -> if (found.none { it.path == f.path }) found.add(f) }
        val extra = found.filter { it.path != root.path }.sortedBy { it.path }
        volumes = listOf("Internal storage" to root) + extra.mapIndexed { i, f -> (if (extra.size == 1) "SD card" else "SD card ${i + 1}") to f }
    }
    /** The volume a tab is on (the internal storage when unsure). */
    fun isSmb(t: TabState) = Smb.isSmb(t.dir.path)
    /** The level above all file systems: a tab there lists the storage volumes and servers. The path never exists on disk. */
    val storageRoot = File("/mpfm-storage")
    fun isStorage(t: TabState) = t.dir.path == storageRoot.path
    fun rootOf(t: TabState): File = if (isStorage(t)) storageRoot else if (isSmb(t)) File(Smb.pseudo(Smb.split(t.dir.path).first, "")) else volumes.map { it.second }.filter { t.dir.path == it.path || t.dir.path.startsWith(it.path + "/") }.maxByOrNull { it.path.length } ?: root
    fun inVolume(f: File) = volumes.any { f.path == it.second.path || f.path.startsWith(it.second.path + "/") }
    /** Opens a typed path; returns an error text or null. */
    fun openTyped(t: TabState, text: String): String? {
        parseSmbAddress(text)?.let { a ->
            smbTab = t
            if (Smb.isConnected(a.host)) showSmb(t, a)
            else {
                val saved = servers.firstOrNull { it.host.equals(a.host, true) }
                if (saved != null) autoConnect(saved, a) else smbAsk = a
            }
            return null
        }
        val f = File(text.trim().ifEmpty { return null }).let { if (it.isAbsolute) it else File(t.dir, it.path) }.canonicalFile
        if (!f.isDirectory) return if (f.exists()) "Not a folder: ${f.name}" else "No such folder"
        if (!inVolume(f)) return "Outside the storage"
        t.archiveTop = null; t.archiveOrigin = null
        go(t, f); return null
    }

    /** The pane pairs (up to 8); only the current one is shown, a swipe switches. */
    val pairs = mutableStateListOf(listOf(PaneState(0), PaneState(1)))
    var pairIndex by mutableIntStateOf(0)
    val panes get() = pairs[pairIndex]
    val allPanes get() = pairs.flatten()
    fun switchPair(delta: Int) {
        val n = (pairIndex + delta).coerceIn(0, pairs.lastIndex)
        if (n == pairIndex) return
        pairIndex = n
        panes.forEach { p -> p.tabs.forEach { reload(it) } }
    }
    /** Adds a pair left (-1) or right (+1) of the current one, starting in the current folders, and shows it. */
    fun addPair(side: Int) {
        if (pairs.size >= 8) { toast("At most 8 pane pairs"); return }
        val at = if (side < 0) pairIndex else pairIndex + 1
        val pair = listOf(PaneState(0), PaneState(1))
        restoring = true
        pair.forEachIndexed { i, p -> newTab(p, if (isStorage(panes[i].tab) || isSmb(panes[i].tab)) root else panes[i].tab.dir) }
        restoring = false
        pairs.add(at, pair)
        pairIndex = at
        focus = 0
        saveSession()
    }
    fun closePair() {
        if (pairs.size < 2) return
        pairs.removeAt(pairIndex)
        pairIndex = pairIndex.coerceAtMost(pairs.lastIndex)
        focus = 0
        panes.forEach { p -> p.tabs.forEach { reload(it) } }
        saveSession()
    }
    private val ui = android.os.Handler(android.os.Looper.getMainLooper())
    /** False while the app is in the background: no automatic retries then. */
    var visible = true

    /** A network tab that failed to load: reconnects and reloads it (a tap, the timer or a new network). */
    fun retrySmb(t: TabState) {
        if (isSmb(t) && t.error != null && !t.loading) reloadSmb(t, force = true)
    }
    private fun retryAllSmb() = allPanes.forEach { p -> p.tabs.forEach { retrySmb(it) } }
    private val retryTimer = object : Runnable {
        override fun run() { if (visible) retryAllSmb(); ui.postDelayed(this, 20_000) }
    }
    init {
        ui.postDelayed(retryTimer, 20_000)
        runCatching {
            context.getSystemService(android.net.ConnectivityManager::class.java).registerDefaultNetworkCallback(object : android.net.ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: android.net.Network) { ui.post { if (visible) retryAllSmb() } }
            })
        }
    }
    /** Set while the connect dialog is open: the address typed (or empty) and the tab that will show the share. */
    var smbAsk by mutableStateOf<SmbAddress?>(null)
    var smbTab: TabState? = null
    var smbError by mutableStateOf("")
    /** The configured servers (see the servers dialog); a saved one opens without asking again. */
    var servers by mutableStateOf(listOf<SmbLogin>())
    /** Copy/move/delete jobs that involve network folders: a queue that runs one job at a time in the background. */
    val xfers = mutableStateListOf<XferJob>()
    private val xferQueue = java.util.concurrent.Executors.newSingleThreadExecutor()
    /** How tab captions look (same settings as the Linux version). */
    var tabFull by mutableStateOf(false)
    var tabCut by mutableStateOf("middle")
    var tabLines by mutableIntStateOf(1)
    var focus by mutableIntStateOf(0)
    /** The preview area replaces the smaller (unfocused) pane. */
    var preview by mutableStateOf(false)
    /** Counts "Reset split" requests from the pane menu. */
    var splitReset by mutableIntStateOf(0)
    var tasks by mutableStateOf(listOf<TaskInfo>())
    var showHidden by mutableStateOf(true)
    var verify by mutableStateOf(false)
    var restore by mutableStateOf(true)
    var autoClear by mutableStateOf(false)
    var pending by mutableStateOf<PendingOp?>(null)
    var message by mutableStateOf<String?>(null)
    private var nextId = 1L
    private val maxTabs = nat("max_tabs").toIntOrNull() ?: 16
    /** Tasks whose result a dialog is waiting for: task id -> what to do with the result. */
    private val waiting = mutableMapOf<Long, (String) -> Unit>()
    private var lastDone = 0

    val pane get() = panes[focus]
    val tab get() = pane.tab
    val otherTab get() = panes[1 - focus].tab

    fun toast(text: String) = Toast.makeText(context, text, Toast.LENGTH_SHORT).show()

    // ---- settings -------------------------------------------------------------------------
    fun loadSettings() {
        servers = Smb.loadServers(context)
        thread { Pictures.clean(context) }
        nat("cfg_get").lines().forEach {
            val f = it.split('\t')
            if (f.size == 2) when (f[0]) {
                "show_hidden" -> showHidden = f[1] == "1"
                "verify_after_copy" -> verify = f[1] == "1"
                "restore_session" -> restore = f[1] == "1"
                "auto_clear_finished" -> autoClear = f[1] == "1"
                "tab_full_path" -> tabFull = f[1] == "1"
                "tab_caption_ellipsis" -> tabCut = f[1]
                "tab_caption_lines" -> tabLines = f[1].toIntOrNull() ?: 1
            }
        }
    }

    /** Tab caption style: 0 folder name, 1 full path cut in the middle, 2 full path cut at the start. */
    val captionChoice get() = if (!tabFull) 0 else if (tabCut == "start") 2 else 1
    fun setCaptionChoice(i: Int) {
        tabFull = i != 0
        nat("cfg_set", "tab_full_path", if (tabFull) "1" else "0")
        if (i != 0) { tabCut = if (i == 2) "start" else "middle"; nat("cfg_text", "tab_caption_ellipsis", tabCut) }
    }
    fun setCaptionLines(n: Int) { tabLines = n; nat("cfg_int", "tab_caption_lines", n) }

    /** Long names in the lists take two lines instead of one. Only this front end has it, so it is not in the shared settings. */
    private val uiPrefs = context.getSharedPreferences("ui", Context.MODE_PRIVATE)
    var wrapNames by mutableStateOf(uiPrefs.getBoolean("wrap_names", true))
        private set
    fun changeWrapNames(on: Boolean) { wrapNames = on; uiPrefs.edit().putBoolean("wrap_names", on).apply() }

    fun setSetting(key: String, on: Boolean) {
        when (key) {
            "show_hidden" -> showHidden = on
            "verify_after_copy" -> verify = on
            "restore_session" -> restore = on
            "auto_clear_finished" -> autoClear = on
        }
        nat("cfg_set", key, if (on) "1" else "0")
        if (key == "show_hidden") allPanes.forEach { p -> p.tabs.forEach { reload(it) } }
    }

    // ---- tabs and navigation ----------------------------------------------------------------
    fun newTab(pane: PaneState, dir: File = pane.tab.dir, sortKey: String = "name", at: Int = pane.tabs.size): TabState? {
        if (pane.tabs.size >= maxTabs) { toast("At most $maxTabs tabs"); return null }
        val t = TabState(nextId++, dir)
        t.applySortKey(sortKey)
        nat("hist_new", t.id, dir.path)
        pane.tabs.add(at.coerceIn(0, pane.tabs.size), t)
        pane.current = pane.tabs.indexOf(t)
        reload(t)
        saveSession()
        return t
    }

    fun closeTab(pane: PaneState, index: Int = pane.current) {
        if (nat("can_close_tab", pane.tabs.size, index) != "true") { toast("The last tab stays"); return }
        val t = pane.tabs[index]
        stopSearch(t)
        nat("closed_push", pane.index, t.dir.path, index, t.sortKey)
        nat("hist_drop", t.id)
        takeOut(pane, index)
        saveSession()
    }

    private fun takeOut(pane: PaneState, index: Int): TabState {
        val t = pane.tabs.removeAt(index)
        pane.current = (if (index < pane.current) pane.current - 1 else pane.current).coerceIn(0, pane.tabs.lastIndex)
        return t
    }

    // ---- tabs across panes ------------------------------------------------------------------
    /** The tab under the finger while it is dragged. */
    var tabDrag by mutableStateOf<TabDrag?>(null)
    /** Where the two panes are in the window; null: not shown. */
    val paneBounds = arrayOfNulls<androidx.compose.ui.geometry.Rect>(2)
    /** The pane the dragged tab would move to, or null. */
    val dropPane get() = tabDrag?.let { d -> (1 - d.pane).takeIf { paneBounds[it]?.contains(d.at) == true } }

    fun other(pane: PaneState) = panes[1 - pane.index]
    fun canMoveTab(pane: PaneState, index: Int = pane.current) = nat("can_move_tab", pane.tabs.size, index, other(pane).tabs.size) == "true"

    /** Moves a tab with its whole state to the end of the other pane and shows it there. */
    fun moveTab(pane: PaneState, index: Int = pane.current) {
        val dest = other(pane)
        if (!canMoveTab(pane, index)) { toast(if (pane.tabs.size < 2) "The last tab stays" else "At most $maxTabs tabs"); return }
        dest.tabs.add(takeOut(pane, index))
        dest.current = dest.tabs.lastIndex
        focus = dest.index
        saveSession()
    }

    /** Opens a tab like the current one of `pane` in `dest`: next to it in the same pane, otherwise last. */
    fun duplicateTab(pane: PaneState, dest: PaneState) {
        val t = pane.tab
        val dir = if (inArchive(t)) t.archiveOrigin ?: root else t.dir
        val copy = newTab(dest, dir, t.sortKey, if (dest === pane) pane.current + 1 else dest.tabs.size) ?: return
        copy.thumbs = t.thumbs
        focus = dest.index
        saveSession()
    }

    fun reopenTab(pane: PaneState) {
        val f = nat("closed_pop", pane.index).split('\t')
        if (f.size < 3) { toast("No closed tab"); return }
        newTab(pane, File(f[0]), f[2], f[1].toIntOrNull() ?: pane.tabs.size)
    }

    fun cycleTab(pane: PaneState, step: Int) {
        pane.current = nat("cycle", pane.current, step, pane.tabs.size).toIntOrNull() ?: 0
    }

    /** The saved login for the server of the network path `path`. */
    fun loginFor(path: String): SmbLogin? = if (Smb.isSmb(path)) Smb.split(path).first.let { host -> servers.firstOrNull { it.host.equals(host, true) } } else null

    private fun reloadSmb(t: TabState, force: Boolean = false) {
        val dir = t.dir.path
        t.loading = true
        // a restored tab or a bookmark: log in with the saved server first
        val host = Smb.split(dir).first
        val saved = servers.firstOrNull { it.host.equals(host, true) }
        Thread {
            val r = runCatching {
                saved?.let { s -> Smb.ensure(s, force)?.let { throw java.io.IOException(it) } }
                Smb.list(dir)
            }
            ui.post {
                if (t.dir.path != dir) return@post
                t.loading = false
                r.onSuccess { l ->
                    t.error = null
                    val keyed = l.filter { showHidden || !it.name.startsWith(".") }
                    val cmp = when (t.sort) {
                        1 -> compareBy<Entry>({ !it.folder }, { it.size })
                        2 -> compareBy<Entry>({ !it.folder }, { it.modified })
                        else -> compareBy<Entry>({ !it.folder }, { it.name.lowercase() })
                    }
                    t.entries = keyed.sortedWith(cmp).let { s -> if (t.desc) s.sortedWith(compareBy<Entry> { !it.folder }.thenComparator { a, b -> -cmp.compare(a, b) }) else s }
                }.onFailure { t.entries = emptyList(); t.error = Smb.friendly(it) }
                t.selected = t.selected.filter { n -> t.entries.any { it.name == n } }.toSet()
                t.histState = nat("hist_state", t.id)
            }
        }.start()
    }

    /** Sorts the tab by `column`; the choice is saved with the session. */
    fun setSort(t: TabState, column: Int, desc: Boolean) {
        t.sort = column
        t.desc = desc
        reload(t)
        saveSession()
    }

    fun reload(t: TabState) {
        if (t.search != null) { // keep the hits that still exist (after delete, move or rename)
            t.entries = t.entries.filter { File(t.dir, it.name).exists() }
            t.selected = t.selected.filter { n -> t.entries.any { it.name == n } }.toSet()
            t.histState = nat("hist_state", t.id)
            return
        }
        if (isStorage(t)) {
            t.error = null
            t.entries = volumes.map { Entry(it.first, true, 0, 0) } + servers.map { Entry("smb: ${it.host}", true, 0, 0) }
            t.selected = emptySet()
            t.histState = nat("hist_state", t.id)
            return
        }
        if (isSmb(t)) { reloadSmb(t); return }
        val raw = nat("list", t.dir.path, t.sort, if (t.desc) 1 else 0, if (showHidden) 1 else 0)
        t.error = if (isError(raw)) errorText(raw) else null
        t.entries = parseListing(raw)
        t.selected = t.selected.filter { n -> t.entries.any { it.name == n } }.toSet()
        t.histState = nat("hist_state", t.id)
    }

    fun reloadAll() = allPanes.forEach { p -> p.tabs.forEach { reload(it) } }

    fun go(t: TabState, dir: File, record: Boolean = true) {
        if (t.search != null) { stopSearch(t); t.search = null } // navigating turns the search tab into a normal tab
        t.dir = dir
        t.selected = emptySet()
        t.filter = ""
        t.previewPath = null
        if (Smb.isSmb(dir.path)) { t.entries = emptyList(); t.error = null; t.loading = true } // no stale list while the new one loads
        if (record) { nat("hist_record", t.id, dir.path); if (!Smb.isSmb(dir.path) && dir != storageRoot) nat("bm", "recent", dir.path) }
        reload(t)
        saveSession()
    }

    private fun historyStep(t: TabState, step: Int) {
        val place = nat("hist_step", t.id, step)
        if (place.isNotEmpty()) go(t, File(place), record = false) else reload(t)
    }
    fun back(t: TabState) = historyStep(t, -1)
    fun forward(t: TabState) = historyStep(t, 1)

    fun canGoUp(t: TabState) = t.archiveTop != null || !isStorage(t)
    /** Goes to the parent folder; at the top of an archive, back to the folder it was opened from. */
    fun up(t: TabState): Boolean {
        val top = t.archiveTop
        if (top != null) {
            if (t.dir == top) {
                val origin = t.archiveOrigin ?: root
                t.archiveTop = null; t.archiveOrigin = null
                go(t, origin)
            } else go(t, t.dir.parentFile ?: top)
            return true
        }
        if (t.search != null) { go(t, t.dir); return true } // closes the search, shows its folder
        if (isStorage(t)) return false
        if (t.dir == rootOf(t)) { go(t, storageRoot); return true }
        go(t, t.dir.parentFile ?: root)
        return true
    }

    // ---- search tab ---------------------------------------------------------------------------
    /** Bumped to move the cursor into the search field of the current search tab. */
    var searchFocus by mutableIntStateOf(0)

    /** Opens a search tab next to the current tab, searching the folder the current tab shows. */
    fun openSearch(pane: PaneState) {
        val t = pane.tab
        if (t.search != null) { searchFocus++; return }
        if (isStorage(t) || isSmb(t) || inArchive(t)) { toast("Search works in folders on this device"); return }
        val st = newTab(pane, t.dir, t.sortKey, pane.current + 1) ?: return
        st.search = SearchState(t.dir, showHidden)
        st.entries = emptyList() // the hits only; the folder's own listing stays out
        searchFocus++
    }

    fun stopSearch(t: TabState) {
        val s = t.search ?: return
        if (s.id != 0L) { nat("search_drop", s.id); s.id = 0 }
        if (s.state == "running") s.state = "stopped"
    }

    /** (Re)starts the search from the current text and options; a blank text shows no results. */
    fun runSearch(t: TabState) {
        val s = t.search ?: return
        stopSearch(t)
        t.entries = emptyList(); t.selected = emptySet(); s.seen = 0
        val sizes = s.minSize.isNotEmpty() || s.maxSize.isNotEmpty()
        val flags = arrayOf(s.scope, if (s.regex) 1 else 0, if (s.word) 1 else 0, if (s.matchCase) 1 else 0)
        val check = nat("search_check", s.text, *flags)
        s.error = if (isError(check)) errorText(check) else null
        if (s.error != null || (s.text.isEmpty() && !sizes)) { s.state = "idle"; return }
        val id = nat("search_start", s.root.path, s.text, *flags, s.minSize, s.maxSize, if (s.hidden) 1 else 0)
        if (isError(id)) { s.error = errorText(id); s.state = "idle"; return }
        s.id = id.toLong(); s.state = "running"
    }

    /** Takes over the hits found since the last call. */
    fun pollSearch(t: TabState) {
        val s = t.search ?: return
        if (s.id == 0L) return
        val lines = nat("search_poll", s.id, s.seen).lines()
        if (isError(lines[0])) { s.state = "idle"; s.error = errorText(lines[0]); return }
        val hits = lines.drop(1).filter { it.isNotEmpty() }
        if (hits.isNotEmpty()) {
            val prefix = s.root.path.trimEnd('/') + "/"
            t.entries = t.entries + hits.map { p -> val f = File(p); Entry(p.removePrefix(prefix), f.isDirectory, f.length(), f.lastModified() / 1000) }
            s.seen += hits.size
        }
        s.state = lines[0]
    }

    /** Leaves the search tab's result list: shows the folder of a hit, with the hit selected. */
    fun showInFolder(t: TabState, e: Entry) {
        val f = File(t.dir, e.name)
        go(t, f.parentFile ?: t.dir)
        t.selected = setOf(f.name)
    }

    fun leaveArchive(t: TabState) {
        val origin = t.archiveOrigin ?: root
        t.archiveTop = null; t.archiveOrigin = null
        go(t, origin)
    }

    fun inArchive(t: TabState) = t.archiveTop != null

    fun open(t: TabState, e: Entry) {
        if (isStorage(t)) {
            if (e.name.startsWith("smb: ")) openServer(e.name.removePrefix("smb: ")) else volumes.firstOrNull { it.first == e.name }?.let { go(t, it.second) }
            return
        }
        val f = File(t.dir, e.name)
        when {
            e.folder -> go(t, f)
            isSmb(t) -> openRemote(f.path)
            nat("is_archive", f.path) == "true" -> openArchive(t, f)
            else -> OpenFile.view(context, f)?.let { toast(it) }
        }
    }

    private fun openArchive(t: TabState, f: File) {
        archiveCache.mkdirs()
        val id = nat("archive_open", f.path, archiveCache.path).toLong()
        toast("Opening ${f.name}")
        waiting[id] = { dir ->
            if (dir.isNotEmpty() && !isError(dir)) {
                t.archiveOrigin = t.dir
                t.archiveTop = File(dir)
                go(t, File(dir))
            }
        }
    }

    /** Follows changes on disk: a visible folder that vanished moves to the nearest existing parent, others are re-read. */
    fun refreshVisible() {
        scanVolumes()
        panes.forEach { p ->
            val t = p.tab
            if (isSmb(t)) return@forEach
            if (isStorage(t)) { reload(t); return@forEach }
            if (!t.dir.isDirectory) {
                var d: File? = t.dir
                while (d != null && !d.isDirectory) d = d.parentFile
                go(t, d?.takeIf { inVolume(it) || t.archiveTop != null } ?: root)
            } else if (tasks.none { it.active }) {
                val before = t.entries
                reload(t)
                if (t.entries == before) t.histState = t.histState // unchanged: nothing else to do
            }
        }
    }

    // ---- network folders ---------------------------------------------------------------------------------
    /** Runs `work` on a thread with a progress dialog; reloads the panes afterwards. */
    fun runXfer(title: String, work: (XferJob) -> Unit, after: () -> Unit = {}) {
        val j = XferJob(title)
        xfers.add(j)
        Transfers.sync(context, true)
        xferQueue.execute {
            if (j.cancel) { j.state = "cancelled"; ui.post { toast("Cancelled") }; return@execute }
            j.state = "running"
            val err = try { work(j); null } catch (e: Throwable) { Smb.friendly(e) }
            j.state = if (err != null) "failed" else if (j.cancel) "cancelled" else "done"
            j.text = err ?: j.text
            ui.post {
                err?.let { toast(it) }
                if (j.cancel) toast("Cancelled")
                reloadAll()
                after()
                if (autoClear && j.state == "done") xfers.remove(j)
            }
        }
    }

    /**
     * Hands a file of a network folder to the app chooser. Videos and music are read by the player
     * straight from the server; other files are downloaded to the cache first.
     */
    /** "Open with…": always shows the list of apps. */
    fun openWith(t: TabState, e: Entry) {
        val f = File(t.dir, e.name)
        if (isSmb(t)) openRemote(f.path, true) else OpenFile.view(context, f, true)?.let { toast(it) }
    }

    fun openRemote(path: String, choose: Boolean = false) {
        if (StreamProvider.streams(Vfs.name(path))) {
            thread {
                val size = runCatching { Vfs.size(path) }
                ui.post {
                    size.onSuccess { s -> StreamProvider.view(context, path, s, choose)?.let { toast(it) } }.onFailure { toast(Smb.friendly(it)) }
                }
            }
            return
        }
        val dir = File(context.cacheDir, "smb-open")
        dir.deleteRecursively(); dir.mkdirs()
        val out = File(dir, Vfs.name(path))
        var complete = false
        runXfer("Downloading", { j ->
            j.text = out.name
            val total = Vfs.size(path).coerceAtLeast(1)
            var done = 0L
            Vfs.input(path).use { i -> out.outputStream().use { o ->
                val buf = ByteArray(128 * 1024)
                while (!j.cancel) { val n = i.read(buf); if (n < 0) break; o.write(buf, 0, n); done += n; j.fraction = (done.toFloat() / total).coerceIn(0f, 1f) }
            } }
            complete = !j.cancel
        }, { if (complete) OpenFile.view(context, out, choose)?.let { toast(it) } })
    }

    private fun showSmb(t: TabState, a: SmbAddress) {
        t.archiveTop = null; t.archiveOrigin = null
        go(t, File(Smb.pseudo(a.host, a.share, a.path)))
    }

    /** Connects with a saved login; if that fails the dialog opens with the reason. */
    private fun autoConnect(saved: SmbLogin, a: SmbAddress) {
        val t = smbTab ?: return
        t.entries = emptyList(); t.loading = true
        Thread {
            val err = Smb.connect(saved)
            ui.post {
                t.loading = false
                if (err == null) showSmb(t, a) else { smbError = err; smbAsk = a }
            }
        }.start()
    }

    /** Called by the connect dialog; `done` gets an error text or null (then the server is saved and shown in the tab). */
    fun smbConnect(l: SmbLogin, path: String, share: String, done: (String?) -> Unit) {
        Thread {
            val err = Smb.connect(l)
            ui.post {
                if (err == null) {
                    saveServer(l)
                    smbAsk = null; smbError = ""
                    smbTab?.let { t -> showSmb(t, SmbAddress(l.host, share, path)) }
                }
                done(err)
            }
        }.start()
    }

    fun saveServer(l: SmbLogin) {
        servers = servers.filter { !it.host.equals(l.host, true) } + l
        Smb.saveServers(context, servers)
    }
    fun removeServer(host: String) {
        servers = servers.filter { !it.host.equals(host, true) }
        Smb.saveServers(context, servers)
    }
    fun connectDialog(host: String = "") { smbTab = tab; smbError = ""; smbAsk = SmbAddress(host, "", "") }
    fun openServer(host: String) { openTyped(tab, "smb://$host") }

    // ---- selection ----------------------------------------------------------------------------
    fun toggle(t: TabState, name: String) { t.selected = if (name in t.selected) t.selected - name else t.selected + name }
    fun selectNone(t: TabState) { t.selected = emptySet() }
    fun selectAll(t: TabState) { t.selected = t.shown.map { it.name }.toSet() }

    /** The tab whose selection an operation uses: the focused one, else the other if only it has one. */
    val sourceIndex get() = if (tab.selected.isNotEmpty() || otherTab.selected.isEmpty()) focus else 1 - focus
    val source get() = panes[sourceIndex].tab
    val target get() = panes[1 - sourceIndex].tab

    // ---- file operations ----------------------------------------------------------------------
    private fun paths(t: TabState) = t.selected.sorted().map { File(t.dir, it).path }

    fun startOp(kind: Int) {
        val src = source
        if (src.selected.isEmpty()) return
        if (isStorage(src) || isStorage(target)) { toast("Open a storage volume first"); return }
        if (target.search != null) { toast("Results of a search cannot receive files; open a folder there"); return }
        if (kind != 0 && inArchive(src)) { toast("An archive is read-only"); return }
        if (kind != 2 && inArchive(target)) { toast("An archive is read-only"); return }
        val sources = paths(src)
        if (kind == 2) return // deletion is confirmed first by the screen
        if (isSmb(src) || isSmb(target)) {
            val dest = target.dir.path
            Thread {
                val conflicts = try { sources.map { Vfs.name(it) }.filter { Vfs.exists(Vfs.join(dest, it)) } } catch (e: Exception) { emptyList() }
                ui.post {
                    if (conflicts.isEmpty() || src.dir == target.dir && kind == 1) submit(kind, sources, dest, 2)
                    else pending = PendingOp(kind, sources, dest, conflicts)
                }
            }.start()
            return
        }
        val conflicts = nat("conflicts", target.dir.path, *sources.toTypedArray()).lines().filter { it.isNotEmpty() }
        if (conflicts.isEmpty() || src.dir == target.dir && kind == 1) submit(kind, sources, target.dir.path, 2)
        else pending = PendingOp(kind, sources, target.dir.path, conflicts)
    }

    fun submit(kind: Int, sources: List<String>, dest: String, conflict: Int) {
        if (Smb.isSmb(dest) || sources.any { Smb.isSmb(it) }) {
            panes[sourceIndex].tab.selected = emptySet()
            runXfer(when (kind) { 0 -> "Copying"; 1 -> "Moving"; else -> "Deleting" }, { j ->
                if (kind == 2) Vfs.deleteAll(j, sources) else Vfs.transfer(j, sources, dest, conflict, kind == 1)
            })
            return
        }
        nat("op", kind, conflict, if (verify && kind != 2) 1 else 0, dest, *sources.toTypedArray())
        panes[sourceIndex].tab.selected = emptySet()
        Transfers.sync(context, true)
    }

    fun deleteSelected() {
        val src = source
        if (inArchive(src)) { toast("An archive is read-only"); return }
        submit(2, paths(src), "", 2)
    }

    fun deletePrompt(): Pair<String, String> {
        if (isSmb(source)) {
            val names = source.selected.sorted()
            return "Delete ${names.size} item(s) on the server?" to (names.take(8).joinToString("\n") + if (names.size > 8) "\n…" else "") + "\n\nThis cannot be undone."
        }
        val f = nat("delete_prompt", "", *paths(source).toTypedArray()).split('\t')
        return f[0] to f.getOrElse(1) { "" }
    }

    fun mkdir(name: String): String {
        if (isStorage(tab)) return "Open a storage volume first"
        if (inArchive(tab)) return "An archive is read-only"
        if (isSmb(tab)) {
            val t = tab; val p = Vfs.join(t.dir.path, name)
            Thread { val e = runCatching { Smb.mkdir(p) }.exceptionOrNull(); ui.post { e?.let { toast(Smb.friendly(it)) }; reload(t) } }.start()
            return ""
        }
        val r = nat("mkdir", tab.dir.path, name)
        reload(tab)
        return if (isError(r)) errorText(r) else ""
    }

    fun rename(newName: String): String {
        val t = source
        if (isStorage(t)) return "Cannot rename a storage volume"
        if (inArchive(t)) return "An archive is read-only"
        if (isSmb(t)) {
            val p = File(t.dir, t.selected.first()).path
            t.selected = emptySet()
            Thread { val e = runCatching { Smb.rename(p, newName) }.exceptionOrNull(); ui.post { e?.let { toast(Smb.friendly(it)) }; reload(t) } }.start()
            return ""
        }
        val r = nat("rename", File(t.dir, t.selected.first()).path, newName)
        t.selected = emptySet()
        reload(t)
        return if (isError(r)) errorText(r) else ""
    }

    // ---- tools -----------------------------------------------------------------------------------
    fun runTool(cmd: String, vararg args: Any, onResult: (String) -> Unit = {}) {
        if (isSmb(source) || isSmb(target)) { toast("Not available for network folders"); return }
        val id = nat(cmd, *args)
        if (isError(id)) { toast(errorText(id)); return }
        waiting[id.toLong()] = onResult
        Transfers.sync(context, true)
    }

    fun zipSelected() {
        val src = source
        val name = if (src.selected.size == 1) src.selected.first().substringBeforeLast('.') else src.dir.name.ifEmpty { "archive" }
        val out = File(target.dir, "$name.zip")
        runTool("zip", out.path, *paths(src).toTypedArray()) { reload(target) }
    }

    fun extractSelected() {
        val src = source
        src.selected.filter { nat("is_archive", File(src.dir, it).path) == "true" }.forEach { n ->
            val stem = nat("archive_stem", n)
            runTool("extract", File(src.dir, n).path, File(target.dir, stem).path) { reload(target) }
        }
    }

    fun addToZip() {
        val dest = target.selected.singleOrNull()?.let { File(target.dir, it) }
        if (dest == null || !dest.name.endsWith(".zip", true)) { toast("Select one .zip in the other pane"); return }
        runTool("addzip", dest.path, *paths(source).toTypedArray())
    }

    // ---- tasks -------------------------------------------------------------------------------------
    /** Polls the core queue; reloads the folders and hands results over when tasks end. */
    fun poll() {
        tasks = parseTasks(nat("poll"))
        val done = tasks.count { !it.active }
        val finished = tasks.filter { !it.active && it.id in waiting.keys }
        finished.forEach { t ->
            val cb = waiting.remove(t.id)
            if (t.state == "done") cb?.invoke(nat("result", t.id))
            else if (t.state == "failed") toast(errorText(nat("result", t.id)).ifEmpty { "${t.title} failed" })
        }
        if (done != lastDone) {
            lastDone = done
            reloadAll()
            if (autoClear) nat("clear_finished")
            tasks.filter { it.state == "failed" && it.id !in waiting }.forEach { toast("${it.title} failed: " + errorText(nat("result", it.id))) }
        }
        Transfers.working = tasks.any { it.active } || xfers.any { it.active }
        if (!Transfers.working && !StreamProvider.busy()) Transfers.sync(context, false)
    }

    // ---- free space and status ---------------------------------------------------------------------------
    fun freeSpace(t: TabState): Long = try { StatFs(t.dir.path).availableBytes } catch (e: Exception) { -1 }

    fun status(t: TabState): String {
        t.search?.let { s ->
            val n = t.entries.size
            return when (s.state) {
                "running" -> "$n found, searching…"
                "stopped" -> "$n found (stopped)"
                "limit" -> "$n found (limit reached, refine the search)"
                else -> if (s.text.isEmpty() && s.minSize.isEmpty() && s.maxSize.isEmpty()) "Type to search" else "$n found"
            }
        }
        val bytes = t.entries.filter { it.name in t.selected }.sumOf { it.size }
        return nat("status", t.shown.size, t.selected.size, bytes, freeSpace(t))
    }

    // ---- session ------------------------------------------------------------------------------------------
    private fun stateArgs(): Array<Any> = allPanes.flatMap { p ->
        listOf(p.current, p.tabs.joinToString("\n") { it.dir.path }, p.tabs.joinToString("\n") { it.sortKey })
    }.toTypedArray()

    private var restoring = false
    /** Which pane pair and which of its panes had the focus. */
    private val focusPrefs get() = context.getSharedPreferences("focus", Context.MODE_PRIVATE)
    fun saveSession() {
        if (restoring || allPanes.any { it.tabs.isEmpty() }) return
        nat("session_save", *stateArgs())
        focusPrefs.edit().putInt("pair", pairIndex).putInt("pane", focus).apply()
    }

    private fun applySession(text: String): Boolean {
        val lines = text.lines().filter { it.isNotEmpty() }.map { it.split('\t') }.filter { it.size >= 4 }
        val count = lines.mapNotNull { it[0].drop(1).toIntOrNull() }.maxOrNull()?.plus(1) ?: return false
        if (lines.none { it[0] == "L0" } || lines.none { it[0] == "R0" }) return false
        restoring = true
        pairs.clear()
        repeat(count) { pairs.add(listOf(PaneState(0), PaneState(1))) }
        pairIndex = pairIndex.coerceIn(0, pairs.lastIndex)
        pairs.forEachIndexed { k, pair ->
            pair.forEachIndexed { i, p ->
                val mine = lines.filter { it[0] == (if (i == 0) "L" else "R") + k }
                p.tabs.clear()
                mine.forEach { f ->
                    val dir = File(f[2]).takeIf { Smb.isSmb(it.path) || (it.isDirectory && inVolume(it)) } ?: root
                    newTab(p, dir, f[3])
                }
                if (p.tabs.isEmpty()) newTab(p, root)
                p.current = mine.firstOrNull()?.get(1)?.toIntOrNull()?.coerceIn(0, p.tabs.lastIndex) ?: 0
            }
        }
        restoring = false
        saveSession()
        return true
    }

    fun restoreSession() {
        scanVolumes()
        // read before restoring the tabs, which saves the session again
        val pair = focusPrefs.getInt("pair", 0)
        val pane = focusPrefs.getInt("pane", 0)
        if (!(restore && applySession(nat("session_load", root.path)))) {
            restoring = true
            panes.forEach { p -> p.tabs.clear(); newTab(p, root) }
            restoring = false
        }
        if (restore) {
            pairIndex = pair.coerceIn(0, pairs.lastIndex)
            focus = pane.coerceIn(0, 1)
        }
    }

    fun savedSessions() = nat("sessions_list").lines().filter { it.isNotEmpty() }
    fun saveNamed(name: String): String { val r = nat("sessions", "put", name, *stateArgs()); return if (isError(r)) errorText(r) else "" }
    fun loadNamed(name: String) { applySession(nat("sessions", "get", name, root.path)) }
    fun removeNamed(name: String) { nat("sessions", "remove", name) }
    fun renameNamed(from: String, to: String): String { val r = nat("sessions", "rename", from, to); return if (isError(r)) errorText(r) else "" }

    // ---- bookmarks ---------------------------------------------------------------------------------------
    /** Bumped whenever the bookmarks change, so that the star in the toolbar follows. */
    var bmVersion by mutableIntStateOf(0)
    fun isBookmarked(t: TabState): Boolean { bmVersion; return nat("bm_list").lines().contains("f\t${t.dir.path}") }
    fun toggleBookmark(t: TabState) { nat("bm", if (isBookmarked(t)) "remove" else "add", t.dir.path); bmVersion++ }
    fun bookmarks(kind: String) = nat("bm_list").lines().filter { it.startsWith("$kind\t") }.map { it.split('\t').drop(1) }
}
