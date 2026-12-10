package de.lolle.mpfm

import android.Manifest
import android.content.Intent
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.horizontalScroll
import androidx.compose.ui.focus.focusRequester
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import kotlinx.coroutines.launch
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalLifecycleOwner
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import java.io.File

class MainActivity : ComponentActivity() {
    private var controller: Controller? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Native.init(filesDir.path, filesDir.resolve("config").path, cacheDir.path)
        if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
        setContent {
            MaterialTheme(colorScheme = if (isSystemInDarkTheme()) darkColorScheme() else lightColorScheme()) {
                Surface(Modifier.fillMaxSize()) { Root(this) { controller = it } }
            }
        }
    }

    override fun onStop() {
        super.onStop()
        controller?.saveSession()
    }
}

/** True once the app may read and write all shared storage with plain file paths. */
fun hasAllFilesAccess(): Boolean = Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()

@Composable
fun Root(activity: ComponentActivity, onController: (Controller) -> Unit) {
    var granted by remember { mutableStateOf(hasAllFilesAccess()) }
    val owner = LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val obs = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) granted = hasAllFilesAccess() }
        owner.lifecycle.addObserver(obs)
        onDispose { owner.lifecycle.removeObserver(obs) }
    }
    if (!granted) {
        Column(Modifier.fillMaxSize().systemBarsPadding().padding(24.dp), verticalArrangement = Arrangement.Center) {
            Text("Multipane File Manager needs access to all files to copy, move and delete them.", style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.height(16.dp))
            Button(onClick = {
                activity.startActivity(Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${activity.packageName}")))
            }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Open settings") }
        }
    } else {
        val c = remember {
            Controller(activity, Environment.getExternalStorageDirectory(), File(activity.cacheDir, "archive")).also {
                it.loadSettings(); it.restoreSession(); onController(it)
            }
        }
        Screen(c)
    }
}

@Composable
fun Screen(c: Controller) {
    val cfg = LocalConfiguration.current
    val landscape = cfg.orientation == Configuration.ORIENTATION_LANDSCAPE
    val phone = cfg.smallestScreenWidthDp < 600
    var dialog by remember { mutableStateOf<Dlg?>(null) }
    var menu by remember { mutableStateOf(false) }
    val showTasks = c.tasks.isNotEmpty()

    LaunchedEffect(Unit) { var n = 0; while (true) { c.poll(); if (++n % 14 == 0) c.refreshVisible(); delay(150) } }
    BackHandler(enabled = c.canGoUp(c.tab)) { c.up(c.tab) }

    // The share rule comes from the shared core; the focused pane animates to it.
    val share = remember(phone) { nat("focus_share", if (phone) 1 else 0).toFloatOrNull() ?: 0.5f }
    val w0 by animateFloatAsState(if (c.focus == 0) share else 1f - share, label = "w0")
    val w1 = 1f - w0

    val src = c.source
    val one = src.selected.size == 1
    val any = src.selected.isNotEmpty()

    Column(Modifier.fillMaxSize().systemBarsPadding().padding(6.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
            Button(onClick = { c.startOp(0) }, enabled = any, modifier = Modifier.heightIn(min = 48.dp), contentPadding = PaddingValues(horizontal = 12.dp)) { Text("Copy") }
            Button(onClick = { c.startOp(1) }, enabled = any, modifier = Modifier.heightIn(min = 48.dp), contentPadding = PaddingValues(horizontal = 12.dp)) { Text("Move") }
            Button(onClick = { dialog = Dlg.Delete }, enabled = any, modifier = Modifier.heightIn(min = 48.dp), contentPadding = PaddingValues(horizontal = 12.dp)) { Text("Delete") }
            val all = c.tab.shown.isNotEmpty() && c.tab.selected.size == c.tab.shown.size
            TextButton(onClick = { if (all) c.selectNone(c.tab) else c.selectAll(c.tab) }, modifier = Modifier.heightIn(min = 48.dp), contentPadding = PaddingValues(horizontal = 8.dp)) { Text(if (all) "None" else "All") }
            Spacer(Modifier.weight(1f))
            if (showTasks) TextButton(onClick = { dialog = Dlg.Tasks }, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(if (c.tasks.any { it.active }) "Tasks (${c.tasks.count { it.active }})" else "Tasks")
            }
            Box {
                TextButton(onClick = { menu = true }, modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "More actions" }) { Text("⋮") }
                DropdownMenu(menu, { menu = false }) {
                    @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) =
                        DropdownMenuItem({ Text(label) }, { menu = false; run() }, enabled = enabled)
                    item("Select all") { c.selectAll(c.tab) }
                    item("Select none", any) { c.selectNone(c.tab) }
                    item("Rename…", one) { dialog = Dlg.Rename }
                    item("Multi-rename…", any && !one) { dialog = Dlg.MultiRename }
                    item("New folder…") { dialog = Dlg.MkDir }
                    item("View file", one && src.entries.firstOrNull { it.name == src.selected.first() }?.folder == false) { dialog = Dlg.Viewer(File(src.dir, src.selected.first()).path) }
                    item("Share…", any) { c.toastIf(OpenFile.share(c.context, src.selected.map { File(src.dir, it) }.filter { it.isFile })) }
                    item("Create zip (into other pane)", any) { c.zipSelected() }
                    item("Extract (into other pane)", any) { c.extractSelected() }
                    item("Add to zip selected in other pane", any) { c.addToZip() }
                    item("SHA-256 of selection", any) {
                        val files = src.selected.map { File(src.dir, it) }.filter { it.isFile }.map { it.path }
                        c.runTool("sums", *files.toTypedArray()) { r -> dialog = Dlg.Result("SHA-256", r.lines().filter { it.isNotEmpty() }.joinToString("\n\n") { l -> val f = l.split('\t'); "${File(f.getOrElse(1) { "" }).name}\n${f[0]}" }) }
                    }
                    item("Write SHA256SUMS here", any) {
                        c.runTool("sums_write", src.dir.path, *src.selected.map { File(src.dir, it).path }.toTypedArray()) { c.reloadAll() }
                    }
                    item("Verify selected .sha256 / SHA256SUMS", one) {
                        c.runTool("verify", File(src.dir, src.selected.first()).path) { r -> dialog = Dlg.Result("Verification", r.ifBlank { "Nothing to verify" }) }
                    }
                    item("Find files…") { dialog = Dlg.Find }
                    item("Compare folders…") { dialog = Dlg.Compare }
                    item("Servers…") { dialog = Dlg.Servers }
                    item("Bookmarks…") { dialog = Dlg.Bookmarks }
                    item("Sessions…") { dialog = Dlg.Sessions }
                    item("Settings…") { dialog = Dlg.Settings }
                }
            }
        }
        tasksStrip(c)
        val pane0: @Composable (Modifier) -> Unit = { PaneView(c, 0, it) { dialog = it } }
        val pane1: @Composable (Modifier) -> Unit = { PaneView(c, 1, it) { dialog = it } }
        if (landscape) {
            Row(Modifier.fillMaxSize().padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                pane0(Modifier.weight(w0.coerceAtLeast(0.01f)).fillMaxHeight())
                pane1(Modifier.weight(w1.coerceAtLeast(0.01f)).fillMaxHeight())
            }
        } else {
            Column(Modifier.fillMaxSize().padding(top = 6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                pane0(Modifier.weight(w0.coerceAtLeast(0.01f)).fillMaxWidth())
                pane1(Modifier.weight(w1.coerceAtLeast(0.01f)).fillMaxWidth())
            }
        }
    }

    c.smbAsk?.let { SmbDialog(c, it) }
    c.job?.let { JobDialog(it) }
    c.pending?.let { p ->
        ConflictDialog(p) { choice ->
            c.pending = null
            if (choice != null) c.submit(p.kind, p.sources, p.dest, choice)
        }
    }
    when (val d = dialog) {
        null -> {}
        Dlg.MkDir -> TextDialog("New folder", "", "Name", { dialog = null }) { c.mkdir(it) }
        Dlg.Rename -> TextDialog("Rename", src.selected.firstOrNull() ?: "", "New name", { dialog = null }) { c.rename(it) }
        Dlg.Delete -> DeleteDialog(c) { dialog = null }
        Dlg.Find -> FindDialog(c) { dialog = null }
        Dlg.Compare -> CompareDialog(c) { dialog = null }
        Dlg.MultiRename -> MultiRenameDialog(c) { dialog = null }
        Dlg.Bookmarks -> BookmarksDialog(c) { dialog = null }
        Dlg.Servers -> ServersDialog(c) { dialog = null }
        Dlg.Sessions -> SessionsDialog(c) { dialog = null }
        Dlg.Settings -> SettingsDialog(c, { dialog = Dlg.About }) { dialog = null }
        Dlg.Tasks -> TasksDialog(c) { dialog = null }
        Dlg.About -> AboutDialog(c) { dialog = null }
        is Dlg.Viewer -> ViewerDialog(d.path) { dialog = null }
        is Dlg.Result -> InfoDialog(d.title, d.text, mono = true) { dialog = null }
    }
}

fun Controller.toastIf(text: String?) { if (text != null) toast(text) }

@Composable
fun tasksStrip(c: Controller) {
    c.tasks.filter { it.state == "running" || it.state == "waiting" }.forEach {
        Text("${it.title}: ${it.state} ${it.text}", style = MaterialTheme.typography.bodySmall)
        if (it.state == "running") LinearProgressIndicator(progress = { it.fraction }, modifier = Modifier.fillMaxWidth())
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun PaneView(c: Controller, index: Int, modifier: Modifier, show: (Dlg) -> Unit) {
    val pane = c.panes[index]
    val t = pane.tab
    val focused = c.focus == index
    val accent = MaterialTheme.colorScheme.primary
    var pmenu by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf(false) }
    Column(
        modifier
            .border(if (focused) 2.dp else 1.dp, if (focused) accent else MaterialTheme.colorScheme.outlineVariant)
            .clickable { c.focus = index }
    ) {
        // tabs
        LazyRow(Modifier.fillMaxWidth()) {
            itemsIndexed(pane.tabs, key = { _, tab -> tab.id }) { i, tab ->
                FilterChip(
                    selected = i == pane.current,
                    onClick = { c.focus = index; if (i == pane.current && pane.tabs.size > 1) c.closeTab(pane, i) else { pane.current = i; c.saveSession() } },
                    label = { Text((c.volumes.firstOrNull { it.second == tab.dir }?.first ?: tab.dir.name.ifEmpty { "/" }) + if (i == pane.current && pane.tabs.size > 1) "  ✕" else "", maxLines = 1) },
                    modifier = Modifier.padding(horizontal = 2.dp).heightIn(min = 48.dp),
                )
            }
            item {
                TextButton(onClick = { c.focus = index; c.newTab(pane) }, modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "New tab" }) { Text("+") }
            }
        }
        // path bar
        Row(
            Modifier.fillMaxWidth().background(if (focused) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant),
            verticalAlignment = Alignment.CenterVertically,
        ) {
                        NavBtn("◀", "Back", t.histState[0] == '1') { c.focus = index; c.back(t) }
            NavBtn("▶", "Forward", t.histState[1] == '1') { c.focus = index; c.forward(t) }
            NavBtn("▲", "Parent folder", c.canGoUp(t)) { c.focus = index; c.up(t) }
            if (editing) AddressEdit(c, t, { editing = false }, Modifier.weight(1f)) else Breadcrumbs(c, index, { editing = true }, { show(Dlg.Servers) }, Modifier.weight(1f))
            Box {
                NavBtn("⋮", "Pane menu", true) { c.focus = index; pmenu = true }
                DropdownMenu(pmenu, { pmenu = false }) {
                    @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) = DropdownMenuItem({ Text(label) }, { pmenu = false; run() }, enabled = enabled)
                    SORT_NAMES.forEachIndexed { i, n -> item((if (t.sort == i) "● " else "○ ") + "Sort by $n") { t.sort = i; c.reload(t) } }
                    item(if (t.desc) "☑ Descending" else "☐ Descending") { t.desc = !t.desc; c.reload(t) }
                    item(if (c.showHidden) "☑ Hidden files" else "☐ Hidden files") { c.setSetting("show_hidden", !c.showHidden) }
                    item(if (t.filterOpen) "Hide filter" else "Filter…") { t.filterOpen = !t.filterOpen; if (!t.filterOpen) t.filter = "" }
                    item(if (t.thumbs) "☑ Thumbnails" else "☐ Thumbnails") { t.thumbs = !t.thumbs }
                    item(if (t.previewOn) "☑ Preview area" else "☐ Preview area") { t.previewOn = !t.previewOn }
                    item("Select all") { c.focus = index; c.selectAll(t) }
                    item("Connect to server…") { c.focus = index; c.connectDialog() }
                    item("Manage servers…") { show(Dlg.Servers) }
                    item("Edit address") { editing = true }
                    item("New tab") { c.newTab(pane) }
                    item("Reopen closed tab") { c.reopenTab(pane) }
                    item("Next tab", pane.tabs.size > 1) { c.cycleTab(pane, 1) }
                    item("Previous tab", pane.tabs.size > 1) { c.cycleTab(pane, -1) }
                    item(if (c.isBookmarked(t)) "★ Remove bookmark" else "☆ Bookmark folder") { c.toggleBookmark(t) }
                }
            }
        }
        if (t.filterOpen) {
            OutlinedTextField(t.filter, { t.filter = it }, singleLine = true, label = { Text("Filter") }, modifier = Modifier.fillMaxWidth())
        }
        t.error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(6.dp)) }
        // list
        val listState = rememberLazyListState()
        Box(Modifier.weight(1f)) {
        LazyColumn(Modifier.fillMaxSize(), state = listState) {
            if (c.canGoUp(t)) item {
                Text("📁 ..", Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { c.focus = index; c.up(t) }.padding(12.dp))
            }
            val shown = t.shown
            if (shown.isEmpty() && t.error == null) item {
                Text(if (t.loading) "Loading…" else if (t.filter.isNotEmpty()) "Nothing matches the filter" else "This folder is empty", Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall)
            }
            items(shown, key = { it.name }) { e ->
                val sel = e.name in t.selected
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .background(if (sel) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                        .combinedClickable(
                            onLongClick = { c.focus = index; c.toggle(t, e.name) },
                            onClick = {
                                // The first tap on the other pane only moves the focus there (the pane grows).
                                if (c.focus != index) { c.focus = index; return@combinedClickable }
                                if (t.selected.isNotEmpty()) c.toggle(t, e.name)
                                else if (t.previewOn && !e.folder && nat("is_image", File(t.dir, e.name).path) == "true") t.previewPath = File(t.dir, e.name).path
                                else c.open(t, e)
                            },
                        ).padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (t.thumbs && !e.folder) Thumb(File(t.dir, e.name), 40)
                    Text(
                        (if (e.folder) "📁 " else "📄 ") + e.name + if (e.folder) "" else "   ${nat("size_text", e.size)}",
                        Modifier.weight(1f), maxLines = 1,
                    )
                }
            }
        }
        ScrollBar(listState, Modifier.align(Alignment.CenterEnd))
        }
        t.previewPath?.takeIf { t.previewOn }?.let { p -> Thumb(File(p), 400, Modifier.fillMaxWidth().height(150.dp), ContentScale.Fit) }
        Text(c.status(t), Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp), style = MaterialTheme.typography.labelSmall, maxLines = 1)
    }
}

/** An image file as a small picture, decoded off the main thread; other files show nothing. */
@Composable
fun Thumb(file: File, size: Int, modifier: Modifier = Modifier.size(40.dp), scale: ContentScale = ContentScale.Crop) {
    val bmp by produceState<Bitmap?>(null, file.path) {
        value = withContext(Dispatchers.IO) {
            if (nat("is_image", file.path) != "true") return@withContext null
            val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(file.path, o)
            var sample = 1
            while (o.outWidth / (sample * 2) >= size * 2 && o.outHeight / (sample * 2) >= size * 2) sample *= 2
            BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })
        }
    }
    bmp?.let { Image(it.asImageBitmap(), contentDescription = file.name, modifier = modifier, contentScale = scale) }
}

/** The address line: every folder of the path is a button that opens it. */
@Composable
fun Breadcrumbs(c: Controller, index: Int, onEdit: () -> Unit, onServers: () -> Unit, modifier: Modifier) {
    val t = c.panes[index].tab
    val top = t.archiveTop
    // label, folder to open; the first crumb of an archive leaves it.
    val crumbs = buildList<Pair<String, File?>> {
        if (top != null) {
            add("[archive ${t.archiveOrigin?.name ?: ""}]" to null)
            var d: File? = t.dir
            val rel = mutableListOf<File>()
            while (d != null && d.path.length >= top.path.length) { rel.add(0, d); if (d == top) break; d = d.parentFile }
            rel.forEach { add((if (it == top) "/" else it.name) to it) }
        } else {
            val rel = mutableListOf<File>()
            var d: File? = t.dir
            val vr = c.rootOf(t)
            while (d != null && d != vr) { rel.add(0, d); d = d.parentFile }
            add((if (c.isSmb(t)) "smb: " + Smb.split(t.dir.path).first else c.volumes.firstOrNull { it.second == c.rootOf(t) }?.first.orEmpty()) to c.rootOf(t))
            rel.forEach { add(it.name to it) }
        }
    }
    val scroll = rememberScrollState()
    LaunchedEffect(t.dir) { scroll.scrollTo(scroll.maxValue) }
    Row(modifier.horizontalScroll(scroll).clickable { onEdit() }, verticalAlignment = Alignment.CenterVertically) {
        crumbs.forEachIndexed { i, (label, dir) ->
            if (i > 0) Text("›", style = MaterialTheme.typography.bodyLarge)
            var vmenu by remember { mutableStateOf(false) }
            Box {
            Text(
                label, style = MaterialTheme.typography.bodyLarge, maxLines = 1,
                color = if (i == crumbs.lastIndex) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.primary,
                modifier = Modifier.heightIn(min = 48.dp).clickable {
                    c.focus = index
                    if (i == 0 && top == null) vmenu = true
                    else if (dir == null) c.leaveArchive(t) else if (i == crumbs.lastIndex) onEdit() else c.go(t, dir)
                }.padding(horizontal = 6.dp).wrapContentHeight(Alignment.CenterVertically),
            )
            DropdownMenu(vmenu, { vmenu = false }) {
                c.volumes.forEach { (n, f) -> DropdownMenuItem({ Text(n) }, { vmenu = false; c.go(t, f) }) }
                c.servers.forEach { sv -> DropdownMenuItem({ Text("smb: ${sv.host}") }, { vmenu = false; c.focus = index; c.openServer(sv.host) }) }
                DropdownMenuItem({ Text("Connect to server…") }, { vmenu = false; c.focus = index; c.connectDialog() })
                DropdownMenuItem({ Text("Manage servers…") }, { vmenu = false; c.focus = index; onServers() })
            }
            }
        }
    }
}

/** Typed address: Done opens the folder; a wrong path keeps the field and shows why. */
@Composable
fun AddressEdit(c: Controller, t: TabState, onDone: () -> Unit, modifier: Modifier) {
    val start = if (c.isSmb(t)) "smb://" + t.dir.path.removePrefix(Smb.PREFIX) else t.dir.path
    var text by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(start, androidx.compose.ui.text.TextRange(start.length))) }
    var err by remember { mutableStateOf<String?>(null) }
    val fr = remember { androidx.compose.ui.focus.FocusRequester() }
    LaunchedEffect(Unit) { fr.requestFocus(); text = text.copy(selection = androidx.compose.ui.text.TextRange(0, text.text.length)) }
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(
            text, { text = it; err = null }, singleLine = true, isError = err != null,
            textStyle = MaterialTheme.typography.bodyLarge,
            supportingText = err?.let { { Text(it) } },
            keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(imeAction = androidx.compose.ui.text.input.ImeAction.Go, keyboardType = androidx.compose.ui.text.input.KeyboardType.Uri),
            keyboardActions = androidx.compose.foundation.text.KeyboardActions(onGo = { err = c.openTyped(t, text.text); if (err == null) onDone() }),
            modifier = Modifier.weight(1f).focusRequester(fr).semantics { contentDescription = "Address" },
        )
        NavBtn("✕", "Cancel address editing", true, onDone)
    }
}

/** A compact toolbar button: 30 dp wide so the address line gets the room, still 48 dp high. */
@Composable
fun NavBtn(label: String, description: String, enabled: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.width(30.dp).height(48.dp).clickable(enabled = enabled, onClick = onClick).semantics { contentDescription = description },
        contentAlignment = Alignment.Center,
    ) { Text(label, color = MaterialTheme.colorScheme.primary.copy(alpha = if (enabled) 1f else 0.35f)) }
}

/** A scroll bar for a list: shows where the visible part is and can be dragged (shown only when the list does not fit). */
@Composable
fun ScrollBar(state: LazyListState, modifier: Modifier) {
    val info = state.layoutInfo
    val total = info.totalItemsCount
    val visible = info.visibleItemsInfo
    if (total == 0 || visible.isEmpty() || (visible.size >= total && state.firstVisibleItemIndex == 0 && state.firstVisibleItemScrollOffset == 0)) return
    val scope = rememberCoroutineScope()
    val density = androidx.compose.ui.platform.LocalDensity.current
    var height by remember { mutableIntStateOf(1) }
    val avg = visible.sumOf { it.size }.toFloat() / visible.size
    val viewport = (info.viewportEndOffset - info.viewportStartOffset).toFloat()
    val position = (state.firstVisibleItemIndex + state.firstVisibleItemScrollOffset / avg.coerceAtLeast(1f)) / total
    val share = (viewport / avg / total).coerceIn(0.05f, 1f)
    val thumb = (height * share).coerceAtLeast(with(density) { 32.dp.toPx() })
    val top = (height - thumb) * (position / (1f - share).coerceAtLeast(0.01f)).coerceIn(0f, 1f)
    Box(
        modifier.width(24.dp).fillMaxHeight().onSizeChanged { height = it.height.coerceAtLeast(1) }
            .pointerInput(total) {
                detectVerticalDragGestures { change, _ ->
                    val f = (change.position.y / height).coerceIn(0f, 1f)
                    scope.launch { state.scrollToItem((f * (total - 1)).toInt()) }
                }
            },
    ) {
        Box(
            Modifier.align(Alignment.TopEnd).offset { androidx.compose.ui.unit.IntOffset(0, top.toInt()) }
                .padding(end = 3.dp).width(6.dp).height(with(density) { thumb.toDp() })
                .background(MaterialTheme.colorScheme.primary.copy(alpha = 0.55f), androidx.compose.foundation.shape.RoundedCornerShape(3.dp)),
        )
    }
}
