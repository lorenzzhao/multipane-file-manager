package de.lolle.mpfm

import android.content.Context
import android.os.StatFs
import android.widget.Toast
import androidx.compose.runtime.*
import java.io.File

/** What an operation needs the user to decide first (name conflicts). */
class PendingOp(val kind: Int, val sources: List<String>, val dest: String, val conflicts: List<String>)

val SORT_NAMES = listOf("Name", "Size", "Modified")

class TabState(val id: Long, start: File) {
    var dir by mutableStateOf(start)
    var sort by mutableIntStateOf(0)
    var desc by mutableStateOf(false)
    var entries by mutableStateOf(listOf<Entry>())
    var selected by mutableStateOf(setOf<String>())
    var filter by mutableStateOf("")
    var filterOpen by mutableStateOf(false)
    var thumbs by mutableStateOf(false)
    var previewPath by mutableStateOf<String?>(null)
    var previewOn by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    var histState by mutableStateOf("00")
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
    fun rootOf(t: TabState): File = volumes.map { it.second }.filter { t.dir.path == it.path || t.dir.path.startsWith(it.path + "/") }.maxByOrNull { it.path.length } ?: root
    fun inVolume(f: File) = volumes.any { f.path == it.second.path || f.path.startsWith(it.second.path + "/") }
    /** Opens a typed path; returns an error text or null. */
    fun openTyped(t: TabState, text: String): String? {
        val f = File(text.trim().ifEmpty { return null }).let { if (it.isAbsolute) it else File(t.dir, it.path) }.canonicalFile
        if (!f.isDirectory) return if (f.exists()) "Not a folder: ${f.name}" else "No such folder"
        if (!inVolume(f)) return "Outside the storage"
        t.archiveTop = null; t.archiveOrigin = null
        go(t, f); return null
    }

    val panes = listOf(PaneState(0), PaneState(1))
    var focus by mutableIntStateOf(0)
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
        nat("cfg_get").lines().forEach {
            val f = it.split('\t')
            if (f.size == 2) when (f[0]) {
                "show_hidden" -> showHidden = f[1] == "1"
                "verify_after_copy" -> verify = f[1] == "1"
                "restore_session" -> restore = f[1] == "1"
                "auto_clear_finished" -> autoClear = f[1] == "1"
            }
        }
    }

    fun setSetting(key: String, on: Boolean) {
        when (key) {
            "show_hidden" -> showHidden = on
            "verify_after_copy" -> verify = on
            "restore_session" -> restore = on
            "auto_clear_finished" -> autoClear = on
        }
        nat("cfg_set", key, if (on) "1" else "0")
        if (key == "show_hidden") panes.forEach { p -> p.tabs.forEach { reload(it) } }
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
        nat("closed_push", pane.index, t.dir.path, index, t.sortKey)
        nat("hist_drop", t.id)
        pane.tabs.removeAt(index)
        pane.current = pane.current.coerceAtMost(pane.tabs.lastIndex).let { if (index < pane.current) pane.current - 1 else it }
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

    fun reload(t: TabState) {
        val raw = nat("list", t.dir.path, t.sort, if (t.desc) 1 else 0, if (showHidden) 1 else 0)
        t.error = if (isError(raw)) errorText(raw) else null
        t.entries = parseListing(raw)
        t.selected = t.selected.filter { n -> t.entries.any { it.name == n } }.toSet()
        t.histState = nat("hist_state", t.id)
    }

    fun reloadAll() = panes.forEach { p -> p.tabs.forEach { reload(it) } }

    fun go(t: TabState, dir: File, record: Boolean = true) {
        t.dir = dir
        t.selected = emptySet()
        t.filter = ""
        t.previewPath = null
        if (record) { nat("hist_record", t.id, dir.path); nat("bm", "recent", dir.path) }
        reload(t)
        saveSession()
    }

    private fun historyStep(t: TabState, step: Int) {
        val place = nat("hist_step", t.id, step)
        if (place.isNotEmpty()) go(t, File(place), record = false) else reload(t)
    }
    fun back(t: TabState) = historyStep(t, -1)
    fun forward(t: TabState) = historyStep(t, 1)

    fun canGoUp(t: TabState) = t.archiveTop != null || t.dir != rootOf(t)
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
        if (t.dir == rootOf(t)) return false
        go(t, t.dir.parentFile ?: root)
        return true
    }

    fun leaveArchive(t: TabState) {
        val origin = t.archiveOrigin ?: root
        t.archiveTop = null; t.archiveOrigin = null
        go(t, origin)
    }

    fun inArchive(t: TabState) = t.archiveTop != null

    fun open(t: TabState, e: Entry) {
        val f = File(t.dir, e.name)
        when {
            e.folder -> go(t, f)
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

    // ---- selection ----------------------------------------------------------------------------
    fun toggle(t: TabState, name: String) { t.selected = if (name in t.selected) t.selected - name else t.selected + name }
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
        if (kind != 0 && inArchive(src)) { toast("An archive is read-only"); return }
        if (kind != 2 && inArchive(target)) { toast("An archive is read-only"); return }
        val sources = paths(src)
        if (kind == 2) return // deletion is confirmed first by the screen
        val conflicts = nat("conflicts", target.dir.path, *sources.toTypedArray()).lines().filter { it.isNotEmpty() }
        if (conflicts.isEmpty() || src.dir == target.dir && kind == 1) submit(kind, sources, target.dir.path, 2)
        else pending = PendingOp(kind, sources, target.dir.path, conflicts)
    }

    fun submit(kind: Int, sources: List<String>, dest: String, conflict: Int) {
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
        val f = nat("delete_prompt", "", *paths(source).toTypedArray()).split('\t')
        return f[0] to f.getOrElse(1) { "" }
    }

    fun mkdir(name: String): String {
        if (inArchive(tab)) return "An archive is read-only"
        val r = nat("mkdir", tab.dir.path, name)
        reload(tab)
        return if (isError(r)) errorText(r) else ""
    }

    fun rename(newName: String): String {
        val t = source
        if (inArchive(t)) return "An archive is read-only"
        val r = nat("rename", File(t.dir, t.selected.first()).path, newName)
        t.selected = emptySet()
        reload(t)
        return if (isError(r)) errorText(r) else ""
    }

    // ---- tools -----------------------------------------------------------------------------------
    fun runTool(cmd: String, vararg args: Any, onResult: (String) -> Unit = {}) {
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
        if (tasks.none { it.active }) Transfers.sync(context, false)
    }

    // ---- free space and status ---------------------------------------------------------------------------
    fun freeSpace(t: TabState): Long = try { StatFs(t.dir.path).availableBytes } catch (e: Exception) { -1 }

    fun status(t: TabState): String {
        val bytes = t.entries.filter { it.name in t.selected }.sumOf { it.size }
        return nat("status", t.shown.size, t.selected.size, bytes, freeSpace(t))
    }

    // ---- session ------------------------------------------------------------------------------------------
    private fun stateArgs(): Array<Any> = panes.flatMap { p ->
        listOf(p.current, p.tabs.joinToString("\n") { it.dir.path }, p.tabs.joinToString("\n") { it.sortKey })
    }.toTypedArray()

    private var restoring = false
    fun saveSession() { if (!restoring && panes.all { it.tabs.isNotEmpty() }) nat("session_save", *stateArgs()) }

    private fun applySession(text: String): Boolean {
        val lines = text.lines().filter { it.isNotEmpty() }.map { it.split('\t') }.filter { it.size >= 4 }
        if (lines.none { it[0] == "L" } || lines.none { it[0] == "R" }) return false
        restoring = true
        panes.forEachIndexed { i, p ->
            val mine = lines.filter { it[0] == if (i == 0) "L" else "R" }
            p.tabs.clear()
            mine.forEach { f ->
                val dir = File(f[2]).takeIf { it.isDirectory && inVolume(it) } ?: root
                newTab(p, dir, f[3])
            }
            p.current = mine.first()[1].toIntOrNull()?.coerceIn(0, p.tabs.lastIndex) ?: 0
        }
        restoring = false
        saveSession()
        return true
    }

    fun restoreSession() {
        scanVolumes()
        if (!(restore && applySession(nat("session_load", root.path)))) {
            restoring = true
            panes.forEach { p -> p.tabs.clear(); newTab(p, root) }
            restoring = false
        }
    }

    fun savedSessions() = nat("sessions_list").lines().filter { it.isNotEmpty() }
    fun saveNamed(name: String): String { val r = nat("sessions", "put", name, *stateArgs()); return if (isError(r)) errorText(r) else "" }
    fun loadNamed(name: String) { applySession(nat("sessions", "get", name, root.path)) }
    fun removeNamed(name: String) { nat("sessions", "remove", name) }
    fun renameNamed(from: String, to: String): String { val r = nat("sessions", "rename", from, to); return if (isError(r)) errorText(r) else "" }

    // ---- bookmarks ---------------------------------------------------------------------------------------
    fun isBookmarked(t: TabState) = nat("bm_list").lines().contains("f\t${t.dir.path}")
    fun toggleBookmark(t: TabState) { nat("bm", if (isBookmarked(t)) "remove" else "add", t.dir.path) }
    fun bookmarks(kind: String) = nat("bm_list").lines().filter { it.startsWith("$kind\t") }.map { it.split('\t').drop(1) }
}
