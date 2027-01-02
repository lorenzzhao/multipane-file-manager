package de.lolle.mpfm

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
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
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.foundation.systemGestureExclusion
import androidx.compose.foundation.gestures.drag
import androidx.compose.foundation.gestures.awaitTouchSlopOrCancellation
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.horizontalScroll
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.focus.focusRequester
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.material3.*
import androidx.compose.runtime.*
import kotlinx.coroutines.flow.collectLatest
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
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
        setContent {
            val dark = isSystemInDarkTheme()
            val scheme = if (Build.VERSION.SDK_INT >= 31) { if (dark) dynamicDarkColorScheme(this) else dynamicLightColorScheme(this) }
                else if (dark) darkColorScheme() else lightColorScheme()
            MaterialTheme(colorScheme = scheme) {
                Surface(Modifier.fillMaxSize()) { Root(this) { controller = it } }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        controller?.visible = true
    }

    override fun onStop() {
        super.onStop()
        controller?.visible = false
        controller?.saveSession()
    }
}

/** The storage permissions of Android 8 to 10, which do not know the all-files permission. */
private val OLD_STORAGE = arrayOf(android.Manifest.permission.READ_EXTERNAL_STORAGE, android.Manifest.permission.WRITE_EXTERNAL_STORAGE)

/** True once the app may read and write all shared storage with plain file paths. */
fun hasAllFilesAccess(context: Context): Boolean =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) Environment.isExternalStorageManager()
    else OLD_STORAGE.all { context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }

@Composable
fun Root(activity: ComponentActivity, onController: (Controller) -> Unit) {
    var granted by remember { mutableStateOf(hasAllFilesAccess(activity)) }
    val owner = LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val obs = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) granted = hasAllFilesAccess(activity) }
        owner.lifecycle.addObserver(obs)
        onDispose { owner.lifecycle.removeObserver(obs) }
    }
    // Android 8 to 10: the system dialog; once it is refused for good the system shows it no more, so the settings page opens instead.
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        granted = hasAllFilesAccess(activity)
        if (!granted && OLD_STORAGE.none { p -> activity.shouldShowRequestPermissionRationale(p) })
            activity.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${activity.packageName}")))
    }
    if (!granted) {
        Column(Modifier.fillMaxSize().systemBarsPadding().padding(24.dp), verticalArrangement = Arrangement.Center) {
            Text("Multipane File Manager needs access to all files to copy, move and delete them.", style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.height(8.dp))
            Text("Your files stay on this device. They leave it only when you copy them to a server you entered, share them, or open them in another app.")
            Spacer(Modifier.height(16.dp))
            Button(onClick = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R)
                    activity.startActivity(Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${activity.packageName}")))
                else ask.launch(OLD_STORAGE)
            }, modifier = Modifier.heightIn(min = 48.dp)) { Text(if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) "Open settings" else "Allow access") }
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

    LaunchedEffect(Unit) { var n = 0; while (true) { c.poll(); if (++n % 14 == 0) c.refreshVisible(); delay(150) } }
    BackHandler(enabled = c.canGoUp(c.tab)) { c.up(c.tab) }

    // The share rule comes from the shared core: the focused pane gets the bigger part. The sash can
    // be dragged; the chosen share then applies to whichever pane has the focus.
    val rule = remember(phone) { nat("focus_share", if (phone) 1 else 0).toFloatOrNull() ?: 0.5f }
    var chosen by remember(phone) { mutableStateOf<Float?>(null) }
    var dragging by remember { mutableStateOf(false) }
    // 0 = the first pane is dragged away completely, 1 = the second one; null = both are visible.
    var edge by remember(phone) { mutableStateOf<Int?>(null) }
    var dragP by remember { mutableFloatStateOf(0.5f) }
    LaunchedEffect(c.splitReset) { chosen = null; edge = null }
    // a hidden pane that gets the focus (a tab was moved there) is shown again, with the normal split
    LaunchedEffect(c.focus) { if (edge == c.focus) { edge = null; chosen = null } }
    val fs = chosen ?: rule
    val target = when (edge) { 0 -> 0f; 1 -> 1f; else -> if (c.focus == 0) fs else 1f - fs }
    val w0 by animateFloatAsState(target, label = "w0", animationSpec = if (dragging) snap() else spring())
    val w1 = 1f - w0

    val src = c.source
    val one = src.selected.size == 1
    val any = src.selected.isNotEmpty()

    // on a narrow screen the buttons get smaller, so that the file menu fits too
    val narrow = cfg.screenWidthDp < 400
    val pad = if (narrow) 4.dp else 9.dp
    val opSize = Modifier.heightIn(min = 48.dp).widthIn(min = if (narrow) 40.dp else 58.dp)

    Column(Modifier.fillMaxSize().systemBarsPadding().padding(6.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.CenterVertically) {
            Button(onClick = { c.startOp(0) }, enabled = any, modifier = opSize, contentPadding = PaddingValues(horizontal = pad)) { Text("Copy") }
            Button(onClick = { c.startOp(1) }, enabled = any, modifier = opSize, contentPadding = PaddingValues(horizontal = pad)) { Text("Move") }
            Button(onClick = { dialog = Dlg.Delete }, enabled = any, modifier = opSize, contentPadding = PaddingValues(horizontal = pad)) { Text("Delete") }
            val ft = c.tab
            NavBtn("◀", "Back", ft.histState[0] == '1') { c.back(ft) }
            NavBtn("▶", "Forward", ft.histState[1] == '1') { c.forward(ft) }
            NavBtn("▲", "Parent folder", c.canGoUp(ft)) { c.up(ft) }
            var bmMenu by remember { mutableStateOf(false) }
            Box {
                val marked = c.isBookmarked(ft)
                NavBtn(if (marked) "★" else "☆", "Bookmarks", true) { bmMenu = true }
                DropdownMenu(bmMenu, { bmMenu = false }) {
                    DropdownMenuItem({ Text("Bookmark current folder") }, { bmMenu = false; c.toggleBookmark(ft); c.toast("Bookmarked") }, enabled = !marked && !c.isStorage(ft))
                    DropdownMenuItem({ Text("Remove bookmark") }, { bmMenu = false; c.toggleBookmark(ft); c.toast("Bookmark removed") }, enabled = marked)
                    DropdownMenuItem({ Text("Bookmark manager…") }, { bmMenu = false; dialog = Dlg.Bookmarks })
                    HorizontalDivider()
                    val list = c.bookmarks("f")
                    if (list.isEmpty()) DropdownMenuItem({ Text("No bookmarks yet") }, {}, enabled = false)
                    list.forEach { f -> DropdownMenuItem({ Text(f[0].substringAfterLast('/').ifEmpty { "/" } + "  –  " + f[0], maxLines = 1) }, { bmMenu = false; c.go(ft, File(f[0])) }) }
                }
            }
            // while files are selected: the menu for them
            val picked = src.entries.firstOrNull { it.name in src.selected }
            if (picked != null) {
                var fileMenu by remember { mutableStateOf(false) }
                Box {
                    NavBtn("☰", "File menu", true) { fileMenu = true }
                    if (fileMenu) EntryMenu(c, src, picked, { fileMenu = false }) { dialog = it }
                }
            }
            Spacer(Modifier.weight(1f))
            Box {
                TextButton(onClick = { menu = true }, contentPadding = PaddingValues(0.dp), modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "More actions" }) { Text("⋮") }
                DropdownMenu(menu, { menu = false }) {
                    @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) =
                        DropdownMenuItem({ Text(label) }, { menu = false; run() }, enabled = enabled)
                    item("Add pane pair on the left") { c.addPair(-1) }
                    item("Add pane pair on the right") { c.addPair(1) }
                    item("Close this pane pair", c.pairs.size > 1) { c.closePair() }
                    HorizontalDivider()
                    item("Compare folders…") { dialog = Dlg.Compare }
                    HorizontalDivider()
                    item("Connect to server…") { c.connectDialog() }
                    item("Manage servers…") { dialog = Dlg.Servers }
                    item("Bookmarks…") { dialog = Dlg.Bookmarks }
                    item("Sessions…") { dialog = Dlg.Sessions }
                    item("Settings…") { dialog = Dlg.Settings }
                }
            }
        }
        tasksStrip(c) { dialog = Dlg.Tasks }
        // The preview area takes the place of the unfocused (smaller) pane.
        val slot: @Composable (Int, Modifier) -> Unit = { i, base ->
            DisposableEffect(i) { onDispose { c.paneBounds[i] = null } }
            val mod = base.onGloballyPositioned { c.paneBounds[i] = it.boundsInWindow() }
                .then(if (c.dropPane == i) Modifier.border(5.dp, MaterialTheme.colorScheme.tertiary, androidx.compose.foundation.shape.RoundedCornerShape(16.dp)) else Modifier)
            if (c.preview && i != c.focus) PreviewArea(c, mod) else PaneView(c, i, mod) { dialog = it }
        }
        var swipe by remember { mutableFloatStateOf(0f) }
        val threshold = with(androidx.compose.ui.platform.LocalDensity.current) { 90.dp.toPx() }
        var origin by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
        BoxWithConstraints(
            Modifier.fillMaxSize().padding(top = 6.dp).onGloballyPositioned { origin = it.positionInWindow() }.pointerInput(c.pairs.size) {
                detectHorizontalDragGestures(
                    onDragStart = { swipe = 0f },
                    onDragEnd = { if (swipe > threshold) c.switchPair(-1) else if (swipe < -threshold) c.switchPair(1); swipe = 0f },
                    onDragCancel = { swipe = 0f },
                ) { _, d -> swipe += d }
            },
        ) {
            val total = with(androidx.compose.ui.platform.LocalDensity.current) { ((if (landscape) maxWidth else maxHeight) - 18.dp).toPx() } // without the sash itself
            val sash: @Composable () -> Unit = {
                Sash(landscape, onDrag = { d ->
                    if (!dragging) { dragging = true; dragP = target }
                    dragP = (dragP + d / total).coerceIn(0f, 1f)
                    edge = if (dragP < 0.03f) 0 else if (dragP > 0.97f) 1 else null
                    val e = edge
                    if (e == null) chosen = (if (c.focus == 0) dragP else 1f - dragP).coerceIn(0.05f, 0.95f)
                    else c.focus = 1 - e // the pane that stays visible gets the focus
                }, onEnd = { dragging = false }, onReset = { chosen = null; edge = null })
            }
            key(c.pairIndex) {
            if (landscape) {
                Row(Modifier.fillMaxSize()) {
                    if (w0 > 0.004f) slot(0, Modifier.weight(w0).fillMaxHeight())
                    sash()
                    if (w1 > 0.004f) slot(1, Modifier.weight(w1).fillMaxHeight())
                }
            } else {
                Column(Modifier.fillMaxSize()) {
                    if (w0 > 0.004f) slot(0, Modifier.weight(w0).fillMaxWidth())
                    sash()
                    if (w1 > 0.004f) slot(1, Modifier.weight(w1).fillMaxWidth())
                }
            }
            }
            // small markers at the screen edges where another pane pair lies in that direction
            if (c.pairIndex > 0) PairMarker(Modifier.align(Alignment.CenterStart), c.pairIndex, true)
            if (c.pairIndex < c.pairs.lastIndex) PairMarker(Modifier.align(Alignment.CenterEnd), c.pairs.lastIndex - c.pairIndex, false)
            c.tabDrag?.let { d -> DraggedTab(d, origin) }
        }
    }

    c.smbAsk?.let { SmbDialog(c, it) }
    c.xfers.firstOrNull { it.state == "running" && !it.hidden }?.let { JobDialog(it) }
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
        Dlg.Compare -> CompareDialog(c) { dialog = null }
        Dlg.Bookmarks -> BookmarksDialog(c) { dialog = null }
        Dlg.Servers -> ServersDialog(c) { dialog = null }
        Dlg.Sessions -> SessionsDialog(c) { dialog = null }
        Dlg.Settings -> SettingsDialog(c, { dialog = Dlg.About }, { dialog = Dlg.Privacy }) { dialog = null }
        Dlg.Tasks -> TasksDialog(c) { dialog = null }
        Dlg.About -> AboutDialog(c) { dialog = null }
        Dlg.Privacy -> AssetDialog(c, "Privacy policy", "", "PRIVACY.md") { dialog = null }
        is Dlg.Viewer -> ViewerDialog(d.path) { dialog = null }
        is Dlg.Result -> InfoDialog(d.title, d.text, mono = true) { dialog = null }
    }
}

fun Controller.toastIf(text: String?) { if (text != null) toast(text) }

@Composable
fun tasksStrip(c: Controller, open: () -> Unit) {
    val core = c.tasks.filter { it.state == "running" || it.state == "waiting" }
    val x = c.xfers.filter { it.active }
    if (core.isEmpty() && x.isEmpty()) return
    Column(Modifier.fillMaxWidth().clickable(onClick = open)) {
        core.forEach {
            Text("${it.title}: ${it.state} ${it.text}", style = MaterialTheme.typography.bodySmall, maxLines = 1)
            if (it.state == "running") LinearProgressIndicator(progress = { it.fraction }, modifier = Modifier.fillMaxWidth())
        }
        x.forEach {
            Text("${it.title}: ${it.state} ${it.text}", style = MaterialTheme.typography.bodySmall, maxLines = 1)
            if (it.state == "running") LinearProgressIndicator(progress = { it.fraction }, modifier = Modifier.fillMaxWidth())
        }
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
    var tmenu by remember { mutableStateOf(false) }
    var editing by remember { mutableStateOf(false) }
    val shape = androidx.compose.foundation.shape.RoundedCornerShape(16.dp)
    Column(
        modifier
            .shadow(if (focused) 6.dp else 0.dp, shape)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerLow)
            .border(if (focused) 2.5.dp else 1.dp, if (focused) accent else MaterialTheme.colorScheme.outlineVariant, shape)
            .clickable { c.focus = index }
    ) {
        // tabs and the pane menu
        Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceContainerHighest.copy(alpha = 0.55f)), verticalAlignment = Alignment.CenterVertically) {
        val tabRow = rememberLazyListState()
        // the current tab is always scrolled into view: when it was just added or moved here, when its
        // folder (and so its width) changed, and when the pane got narrower
        LaunchedEffect(pane.current, pane.tabs.size, t.dir, t.search != null, t.filter.isNotEmpty()) {
            snapshotFlow { tabRow.layoutInfo.viewportSize.width }.collectLatest {
                withFrameNanos { } // the new sizes are known after the next layout
                val row = tabRow.layoutInfo
                val item = row.visibleItemsInfo.firstOrNull { it.index == pane.current }
                if (item == null || item.offset < 0 || item.offset + item.size > row.viewportEndOffset) tabRow.animateScrollToItem(pane.current)
            }
        }
        BoxWithConstraints(Modifier.weight(1f)) {
        // a tab is never wider than the row, so that its close button can always be seen
        val tabWidth = minOf(170.dp, maxWidth - 3.dp).coerceAtLeast(0.dp)
        LazyRow(Modifier.fillMaxWidth(), state = tabRow) {
            itemsIndexed(pane.tabs, key = { _, tab -> tab.id }) { i, tab ->
                val shown = if (c.isSmb(tab)) "smb://" + tab.dir.path.removePrefix(Smb.PREFIX) else tab.dir.path
                val vol = if (!c.tabFull) c.volumes.firstOrNull { it.second == tab.dir }?.first else null
                // the caption is built by the shared core (folder name, or the full path cut as chosen)
                val caption = if (c.isStorage(tab)) "Storage" else vol ?: nat("caption", shown, if (c.tabFull) 1 else 0, 20, c.tabLines, c.tabCut)
                val filtered = tab.search == null && tab.filter.isNotEmpty()
                val text = if (tab.search != null) "search: $caption" else if (filtered) "filter: $caption" else caption
                TabItem(text, i == pane.current, focused, pane.tabs.size > 1, c.tabLines, tabWidth, search = tab.search != null, filtered = filtered,
                    onClick = { c.focus = index; if (i != pane.current) { pane.current = i; c.saveSession() } },
                    onClose = { c.focus = index; c.closeTab(pane, i) },
                    drag = Modifier.tabDrag(c, pane, tab, text))
            }
            item {
                TextButton(onClick = { c.focus = index; c.newTab(pane) }, modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "New tab" }) { Text("+") }
            }
        }
        }
        Box {
            NavBtn("⋮", "Pane menu", true) { c.focus = index; pmenu = true }
            DropdownMenu(pmenu, { pmenu = false }) {
                @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) = DropdownMenuItem({ Text(label) }, { pmenu = false; run() }, enabled = enabled)
                item(if (c.preview) "☑ Preview area" else "☐ Preview area") { c.preview = !c.preview }
                item("Task queue" + (c.tasks.count { it.active } + c.xfers.count { it.active }).let { if (it > 0) " ($it)" else "" } + "…") { show(Dlg.Tasks) }
                var recentOpen by remember { mutableStateOf(false) }
                item("Recent folders ▸") { pmenu = true; recentOpen = true }
                DropdownMenu(recentOpen, { recentOpen = false }) {
                    val recent = c.bookmarks("r").take(15)
                    if (recent.isEmpty()) DropdownMenuItem({ Text("No recent folders") }, {}, enabled = false)
                    recent.forEach { f -> DropdownMenuItem({ Text(f[0], maxLines = 1) }, { recentOpen = false; pmenu = false; c.go(t, File(f[0])) }) }
                }
                item("Reopen closed tab") { c.reopenTab(pane) }
                item("Reset split") { c.splitReset++ }
                HorizontalDivider()
                listOf("Tab caption: folder name", "Tab caption: full path, cut in the middle", "Tab caption: full path, cut at the start").forEachIndexed { i, n ->
                    item((if (c.captionChoice == i) "● " else "○ ") + n) { c.setCaptionChoice(i) }
                }
                item("Caption lines: ${c.tabLines} (tap for more)") { pmenu = true; c.setCaptionLines(c.tabLines % 6 + 1) }
            }
        }
        }
        HorizontalDivider(color = MaterialTheme.colorScheme.outline.copy(alpha = 0.5f))
        // path bar
        Row(
            Modifier.fillMaxWidth().background(if (focused) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface),
            verticalAlignment = Alignment.CenterVertically,
        ) {
                        if (editing) AddressEdit(c, t, { editing = false }, Modifier.weight(1f)) else Breadcrumbs(c, index, { editing = true }, { show(Dlg.Servers) }, Modifier.weight(1f))
            Box {
                NavBtn("⋮", "Tab menu", true) { c.focus = index; tmenu = true }
                DropdownMenu(tmenu, { tmenu = false }) {
                    val sel = t.selected
                    val one = sel.size == 1
                    val any = sel.isNotEmpty()
                    @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) =
                        DropdownMenuItem({ Text(label) }, { tmenu = false; c.focus = index; run() }, enabled = enabled)
                    item("Search…") { c.openSearch(pane) }
                    HorizontalDivider()
                    item("Select all") { c.selectAll(t) }
                    item("Select none", any) { c.selectNone(t) }
                    HorizontalDivider()
                    if (t.search == null) item("New folder…") { show(Dlg.MkDir) }
                    HorizontalDivider()
                    SORT_NAMES.forEachIndexed { i, n -> item((if (t.sort == i) "● " else "○ ") + "Sort by $n") { c.setSort(t, i, t.desc) } }
                    item(if (t.desc) "☑ Descending" else "☐ Descending") { c.setSort(t, t.sort, !t.desc) }
                    item(if (c.showHidden) "☑ Hidden files" else "☐ Hidden files") { c.setSetting("show_hidden", !c.showHidden) }
                    item(if (t.thumbs) "☑ Thumbnails" else "☐ Thumbnails") { t.thumbs = !t.thumbs }
                    item(if (t.filterOpen) "Hide filter" else "Filter…") { t.filterOpen = !t.filterOpen; if (!t.filterOpen) t.filter = "" }
                    HorizontalDivider()
                    item("Move tab to other pane", c.canMoveTab(pane)) { c.moveTab(pane) }
                    item("Duplicate tab to other pane") { c.duplicateTab(pane, c.other(pane)) }
                    item("Duplicate tab to this pane") { c.duplicateTab(pane, pane) }
                    HorizontalDivider()
                    if (!c.isStorage(t)) item(if (c.isBookmarked(t)) "★ Remove bookmark" else "☆ Bookmark folder") { c.toggleBookmark(t) }
                }
            }
        }
        t.search?.let { SearchBar(c, t, it) }
        if (t.filterOpen) {
            OutlinedTextField(t.filter, { t.filter = it }, singleLine = true, label = { Text("Filter") }, modifier = Modifier.fillMaxWidth())
        }
        t.error?.let { Text(it + if (c.isSmb(t)) " – tap to retry" else "", color = MaterialTheme.colorScheme.error, modifier = Modifier.fillMaxWidth().clickable(enabled = c.isSmb(t)) { c.focus = index; c.retrySmb(t) }.padding(6.dp)) }
        // list
        val listState = rememberLazyListState()
        Box(Modifier.weight(1f).then(if (t.error != null && c.isSmb(t)) Modifier.clickable { c.focus = index; c.retrySmb(t) } else Modifier)) {
        LazyColumn(Modifier.fillMaxSize(), state = listState) {
            if (c.canGoUp(t)) item {
                Text("📁 ..", Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { c.focus = index; c.up(t) }.padding(12.dp))
            }
            val shown = t.shown
            if (shown.isEmpty() && t.error == null) item {
                Text(t.search?.let { sr -> if (sr.error != null) "Fix the search text" else when { sr.state == "running" -> "Searching…"; sr.state == "idle" -> "Type to search in ${sr.root.name.ifEmpty { "/" }}"; else -> "Nothing found" } } ?: if (t.loading) "Loading…" else if (t.filter.isNotEmpty()) "Nothing matches the filter" else "This folder is empty", Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall)
            }
            items(shown, key = { it.name }) { e ->
                val sel = e.name in t.selected
                Row(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .background(if (sel) MaterialTheme.colorScheme.secondaryContainer else Color.Transparent)
                        .combinedClickable(
                            onLongClick = { c.focus = index; if (c.isStorage(t)) return@combinedClickable; if (e.name !in t.selected) c.toggle(t, e.name) },
                            onClick = {
                                // The first tap on the other pane only moves the focus there (the pane grows).
                                if (c.focus != index) { c.focus = index; return@combinedClickable }
                                if (t.selected.isNotEmpty()) c.toggle(t, e.name)
                                else if (c.preview && !e.folder && nat("is_image", File(t.dir, e.name).path) == "true") t.previewPath = File(t.dir, e.name).path
                                else c.open(t, e)
                            },
                        ).padding(horizontal = 12.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (t.thumbs && !e.folder) Thumb(c, File(t.dir, e.name), e.modified)
                    Column(Modifier.weight(1f)) {
                        // The icon is a text of its own: in one text with the name, a long name without
                        // spaces would move to the next line as a whole and leave only the icon visible.
                        Row {
                            Text(if (e.folder) "📁 " else "📄 ", maxLines = 1)
                            FileName(e.name, if (c.wrapNames) 2 else 1, Modifier.weight(1f))
                        }
                        val sub = listOfNotNull(
                            if (e.folder) null else nat("size_text", e.size),
                            if (e.modified > 0) java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT).format(java.util.Date(e.modified * 1000)) else null,
                        ).joinToString("  ·  ")
                        if (sub.isNotEmpty()) Text(sub, maxLines = 1, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.4f))
            }
        }
        ScrollBar(listState, Modifier.align(Alignment.CenterEnd))
        }
        Text(c.status(t), Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp), style = MaterialTheme.typography.labelSmall, maxLines = 1)
    }
}

/** A file name on at most [lines] lines; a longer one is cut in the middle, so its start and its end stay visible. */
@Composable
fun FileName(name: String, lines: Int, modifier: Modifier = Modifier) {
    val measurer = androidx.compose.ui.text.rememberTextMeasurer()
    val style = LocalTextStyle.current
    BoxWithConstraints(modifier) {
        val width = constraints.maxWidth
        val shown = remember(name, lines, width, style, androidx.compose.ui.platform.LocalDensity.current) {
            cutMiddle(name) {
                !measurer.measure(it, style, softWrap = lines > 1, maxLines = lines, constraints = androidx.compose.ui.unit.Constraints(maxWidth = width)).hasVisualOverflow
            }
        }
        Text(shown, Modifier.semantics { contentDescription = name }, maxLines = lines, softWrap = lines > 1)
    }
}

/** [name] itself when it [fits], otherwise its longest form with "…" in the middle that does. */
fun cutMiddle(name: String, fits: (String) -> Boolean): String {
    if (fits(name)) return name
    fun cut(keep: Int): String {
        var head = (keep + 1) / 2
        var tail = name.length - keep / 2
        // never split a character that takes two code units (emoji)
        if (head > 0 && name[head - 1].isHighSurrogate()) head--
        if (tail < name.length && name[tail].isLowSurrogate()) tail++
        return name.substring(0, head) + "…" + name.substring(tail)
    }
    var low = 0
    var high = name.length - 1
    while (low < high) {
        val mid = (low + high + 1) / 2
        if (fits(cut(mid))) low = mid else high = mid - 1
    }
    return cut(low)
}

/** The picture `file` (on the device or in a network folder), loaded off the main thread. */
@Composable
fun picture(c: Controller, file: File, size: Int, thumbnail: Boolean, stamp: Long, attempt: Int = 0): Picture {
    val state by produceState<Picture>(Picture.Loading, file.path, stamp, attempt) {
        value = Picture.Loading
        value = Pictures.load(c.context, file.path, size, thumbnail, stamp, c.loginFor(file.path))
    }
    return state
}

/** An image file as a small picture; other files show nothing. */
@Composable
fun Thumb(c: Controller, file: File, stamp: Long) {
    val p = picture(c, file, 40, true, stamp)
    if (p is Picture.Ready) Image(p.bitmap.asImageBitmap(), contentDescription = file.name, modifier = Modifier.size(40.dp), contentScale = ContentScale.Crop)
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
        } else if (c.isStorage(t)) {
            add("💾 Storage" to c.storageRoot)
        } else {
            add("💾" to c.storageRoot) // one level above the volumes: the list of file systems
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
            Text(
                label, style = MaterialTheme.typography.bodyLarge, maxLines = 1,
                color = if (i == crumbs.lastIndex) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.primary,
                modifier = Modifier.heightIn(min = 48.dp).clickable {
                    c.focus = index
                    if (dir == null) c.leaveArchive(t) else if (i == crumbs.lastIndex) { if (!c.isStorage(t)) onEdit() } else c.go(t, dir)
                }.padding(horizontal = 6.dp).wrapContentHeight(Alignment.CenterVertically),
            )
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
        NavBtn("✕", "Cancel address editing", true, onClick = onDone)
    }
}

/** A compact toolbar button: 30 dp wide so the address line gets the room, still 48 dp high. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun NavBtn(label: String, description: String, enabled: Boolean, onLong: (() -> Unit)? = null, onClick: () -> Unit) {
    Box(
        Modifier.width(30.dp).height(48.dp).combinedClickable(enabled = enabled, onLongClick = onLong, onClick = onClick).semantics { contentDescription = description },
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

/** The draggable divider between the panes; a double tap restores the automatic split. */
@Composable
fun Sash(horizontal: Boolean, onDrag: (Float) -> Unit, onEnd: () -> Unit, onReset: () -> Unit) {
    val density = androidx.compose.ui.platform.LocalDensity.current.density
    // The gesture handlers live longer than one composition, so they must call the current callbacks.
    val moveBy by rememberUpdatedState(onDrag)
    val end by rememberUpdatedState(onEnd)
    val reset by rememberUpdatedState(onReset)
    // The sash moves while it is dragged, so the finger is followed in window coordinates.
    var coords by remember { mutableStateOf<androidx.compose.ui.layout.LayoutCoordinates?>(null, neverEqualPolicy()) }
    val m = if (horizontal) Modifier.width(18.dp).fillMaxHeight() else Modifier.height(18.dp).fillMaxWidth()
    Box(
        m.pointerInput(horizontal) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                // counted from the touch point, so the handle stays under the finger
                var last = coords?.localToRoot(down.position) ?: down.position
                fun follow(change: androidx.compose.ui.input.pointer.PointerInputChange) {
                    change.consume()
                    val now = coords?.localToRoot(change.position) ?: change.position
                    val moved = now - last
                    last = now
                    moveBy(if (horizontal) moved.x else moved.y)
                }
                val start = awaitTouchSlopOrCancellation(down.id) { change, _ -> change.consume() }
                if (start != null) {
                    follow(start)
                    try { drag(start.id) { follow(it) } } finally { end() }
                }
            }
        }.pointerInput(Unit) { detectTapGestures(onDoubleTap = { reset() }) }
            .onGloballyPositioned { coords = it }
            // At the screen edge the system would take the drag as its Back gesture. Android grants an app
            // at most 200 dp per edge, so only the area around the handle is reserved.
            .systemGestureExclusion {
                val half = 90 * density
                val mid = it.size.height / 2f
                if (horizontal) androidx.compose.ui.geometry.Rect(0f, mid - half, it.size.width.toFloat(), mid + half)
                else androidx.compose.ui.geometry.Rect(0f, 0f, it.size.width.toFloat(), it.size.height.toFloat())
            }
            .semantics { contentDescription = "Split between the panes" },
        contentAlignment = Alignment.Center,
    ) {
        Box((if (horizontal) Modifier.width(4.dp).height(40.dp) else Modifier.height(4.dp).width(40.dp))
            .background(MaterialTheme.colorScheme.outline, androidx.compose.foundation.shape.RoundedCornerShape(2.dp)))
    }
}

/** The preview area: the image last tapped in the focused pane, in place of the smaller pane. */
@Composable
fun PreviewArea(c: Controller, modifier: Modifier) {
    val p = c.source.previewPath
    Box(modifier.border(1.dp, MaterialTheme.colorScheme.outlineVariant), contentAlignment = Alignment.Center) {
        if (p == null) Text("Tap an image to preview it", style = MaterialTheme.typography.bodySmall)
        else {
            val name = Vfs.name(p)
            var attempt by remember(p) { mutableIntStateOf(0) }
            when (val pic = picture(c, File(p), 1200, false, c.source.entries.firstOrNull { it.name == name }?.modified ?: 0, attempt)) {
                is Picture.Ready -> Image(pic.bitmap.asImageBitmap(), contentDescription = name, modifier = Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
                is Picture.Loading -> Text("Loading $name…", Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall)
                is Picture.Failed -> Text("$name: ${pic.reason} – tap to retry", Modifier.clickable { attempt++ }.padding(12.dp), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

/** The file menu: the commands for the selected files and folders of a tab; `e` is the first of them. */
@Composable
fun EntryMenu(c: Controller, t: TabState, e: Entry, close: () -> Unit, show: (Dlg) -> Unit) {
    val sel = t.selected
    val one = sel.size == 1
    val files = sel.map { File(t.dir, it) }
    val smb = c.isSmb(t)
    DropdownMenu(true, close) {
        @Composable fun item(label: String, enabled: Boolean = true, run: () -> Unit) =
            DropdownMenuItem({ Text(label) }, { close(); c.focus = c.sourceIndex; run() }, enabled = enabled)
        val n = if (sel.size > 1) " (${sel.size})" else ""
        item("Copy to other pane$n") { c.startOp(0) }
        item("Move to other pane$n") { c.startOp(1) }
        item("Delete$n…") { show(Dlg.Delete) }
        HorizontalDivider()
        item("Rename…", one) { show(Dlg.Rename) }
        item("Open with…", one && !e.folder) { c.openWith(t, e) }
        item("View file", one && !e.folder && !smb) { show(Dlg.Viewer(File(t.dir, e.name).path)) }
        item("Share…", !smb && files.any { it.isFile }) { c.toastIf(OpenFile.share(c.context, files.filter { it.isFile })) }
        if (t.search != null) item("Show in folder", one) { c.showInFolder(t, e) }
        item("Select none") { c.selectNone(t) }
        if (!smb) {
            HorizontalDivider()
            item("Create zip (into other pane)") { c.zipSelected() }
            item("Extract (into other pane)", one && !e.folder) { c.extractSelected() }
            item("Add to zip selected in other pane") { c.addToZip() }
            item("SHA-256 of selection", files.any { it.isFile }) {
                c.runTool("sums", *files.filter { it.isFile }.map { it.path }.toTypedArray()) { r -> show(Dlg.Result("SHA-256", r.lines().filter { it.isNotEmpty() }.joinToString("\n\n") { l -> val f = l.split('\t'); "${File(f.getOrElse(1) { "" }).name}\n${f[0]}" })) }
            }
            item("Write SHA256SUMS here") { c.runTool("sums_write", t.dir.path, *files.map { it.path }.toTypedArray()) { c.reloadAll() } }
            item("Verify .sha256 / SHA256SUMS", one && !e.folder) { c.runTool("verify", File(t.dir, e.name).path) { r -> show(Dlg.Result("Verification", r.ifBlank { "Nothing to verify" })) } }
        }
    }
}

val SearchBlue = Color(0xFF1E88E5)
val FilterGreen = Color(0xFF2E9E5B)

/** A tab: the selected one has the colour of the address line under it, so that both look like one piece. A search tab is blue, a filtered one green. */
@Composable
fun TabItem(text: String, selected: Boolean, paneFocused: Boolean, canClose: Boolean, lines: Int, maxWidth: androidx.compose.ui.unit.Dp, onClick: () -> Unit, onClose: () -> Unit, search: Boolean = false, filtered: Boolean = false, drag: Modifier = Modifier) {
    val cs = MaterialTheme.colorScheme
    val mark = if (search) SearchBlue else if (filtered) FilterGreen else null
    val bg = if (mark != null) mark.copy(alpha = if (selected) 0.32f else 0.14f) else if (!selected) Color.Transparent else if (paneFocused) cs.primaryContainer else cs.surface
    Row(
        Modifier.padding(start = 3.dp, top = 4.dp).heightIn(min = 44.dp).widthIn(max = maxWidth)
            .clip(androidx.compose.foundation.shape.RoundedCornerShape(topStart = 12.dp, topEnd = 12.dp))
            .background(bg).clickable(onClick = onClick).then(drag).padding(start = 12.dp, end = if (selected && canClose) 2.dp else 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // the caption only gets the room the close button leaves
        Text(
            text, Modifier.weight(1f, fill = false), maxLines = lines, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis, style = MaterialTheme.typography.labelLarge,
            fontWeight = if (selected) androidx.compose.ui.text.font.FontWeight.SemiBold else androidx.compose.ui.text.font.FontWeight.Normal,
            color = if (search) (if (isSystemInDarkTheme()) Color(0xFF90CAF9) else Color(0xFF0D47A1)) else if (filtered) (if (isSystemInDarkTheme()) Color(0xFFA5D6A7) else Color(0xFF1B5E20)) else if (selected) (if (paneFocused) cs.onPrimaryContainer else cs.onSurface) else cs.onSurfaceVariant,
        )
        if (selected && canClose) Box(Modifier.size(36.dp).clickable(onClick = onClose).semantics { contentDescription = "Close tab" }, contentAlignment = Alignment.Center) {
            Text("✕", style = MaterialTheme.typography.labelMedium, color = cs.onSurfaceVariant)
        }
    }
}

/** Holding a tab and then moving the finger picks it up; released over the other pane, it moves there. */
@Composable
fun Modifier.tabDrag(c: Controller, pane: PaneState, tab: TabState, caption: String): Modifier {
    var place by remember { mutableStateOf<androidx.compose.ui.layout.LayoutCoordinates?>(null) }
    val text by rememberUpdatedState(caption)
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    fun at(local: androidx.compose.ui.geometry.Offset) = place?.takeIf { it.isAttached }?.localToWindow(local)
    return onGloballyPositioned { place = it }.pointerInput(pane, tab) {
        detectDragGesturesAfterLongPress(
            onDragStart = { start ->
                haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                at(start)?.let { c.tabDrag = TabDrag(pane.index, text, it) }
            },
            onDragEnd = {
                val drop = c.dropPane != null
                c.tabDrag = null
                val i = pane.tabs.indexOf(tab)
                if (drop && i >= 0) c.moveTab(pane, i)
            },
            onDragCancel = { c.tabDrag = null },
        ) { change, _ -> at(change.position)?.let { p -> c.tabDrag = c.tabDrag?.copy(at = p) } }
    }
}

/** The caption of the dragged tab, just above the finger. */
@Composable
fun DraggedTab(d: TabDrag, origin: androidx.compose.ui.geometry.Offset) {
    Surface(
        Modifier.offset { androidx.compose.ui.unit.IntOffset((d.at.x - origin.x).toInt() - 40.dp.roundToPx(), (d.at.y - origin.y).toInt() - 64.dp.roundToPx()) }.widthIn(max = 200.dp),
        shape = androidx.compose.foundation.shape.RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.tertiaryContainer, shadowElevation = 8.dp,
    ) { Text(d.caption, Modifier.padding(horizontal = 14.dp, vertical = 10.dp), maxLines = 1, style = MaterialTheme.typography.labelLarge) }
}

/** The edge marker: more pane pairs lie on this side (the number says how many). */
@Composable
fun PairMarker(modifier: Modifier, count: Int, left: Boolean) {
    val shape = if (left) androidx.compose.foundation.shape.RoundedCornerShape(topEnd = 8.dp, bottomEnd = 8.dp)
        else androidx.compose.foundation.shape.RoundedCornerShape(topStart = 8.dp, bottomStart = 8.dp)
    Box(
        modifier.width(8.dp).height(if (count > 1) 56.dp else 40.dp).background(MaterialTheme.colorScheme.primary.copy(alpha = 0.55f), shape)
            .semantics { contentDescription = if (left) "Pane pair to the left" else "Pane pair to the right" },
    )
}


/** A small on/off button for the search options; shows its state with a filled background. */
@Composable
fun OptionChip(label: androidx.compose.ui.text.AnnotatedString, on: Boolean, description: String, onClick: () -> Unit) {
    val cs = MaterialTheme.colorScheme
    val shape = androidx.compose.foundation.shape.RoundedCornerShape(8.dp)
    Box(
        Modifier.padding(horizontal = 1.dp).size(width = 38.dp, height = 36.dp).clip(shape)
            .background(if (on) cs.primaryContainer else Color.Transparent)
            .border(1.dp, if (on) cs.primary else Color.Transparent, shape)
            .clickable(onClick = onClick).semantics { contentDescription = description + if (on) ", on" else ", off" },
        contentAlignment = Alignment.Center,
    ) { Text(label, style = MaterialTheme.typography.labelLarge, color = if (on) cs.onPrimaryContainer else cs.onSurfaceVariant) }
}

@Composable
fun ScopeChip(label: String, on: Boolean, onClick: () -> Unit) {
    FilterChip(on, onClick, label = { Text(label) }, modifier = Modifier.padding(end = 6.dp))
}

/** The search tab's input: text field with the three option toggles, scope chips, size range. */
@Composable
fun SearchBar(c: Controller, t: TabState, s: SearchState) {
    val focus = remember { androidx.compose.ui.focus.FocusRequester() }
    LaunchedEffect(c.searchFocus) { focus.requestFocus() }
    // a short pause after typing, then (re)start the search with the new text or options
    LaunchedEffect(s.text, s.scope, s.regex, s.word, s.matchCase, s.minSize, s.maxSize, s.hidden) { delay(350); c.runSearch(t) }
    LaunchedEffect(s.id) {
        while (s.id != 0L) {
            c.pollSearch(t)
            if (s.state != "running") break
            delay(250)
        }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 2.dp)) {
        OutlinedTextField(
            s.text, { s.text = it }, singleLine = true, isError = s.error != null,
            label = { Text("Search in ${s.root.name.ifEmpty { "/" }}") },
            supportingText = s.error?.let { m -> { Text(m) } },
            modifier = Modifier.fillMaxWidth().focusRequester(focus),
            trailingIcon = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    OptionChip(androidx.compose.ui.text.AnnotatedString("Aa"), s.matchCase, "Match case") { s.matchCase = !s.matchCase }
                    OptionChip(androidx.compose.ui.text.buildAnnotatedString { pushStyle(androidx.compose.ui.text.SpanStyle(textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline)); append("ab"); pop() }, s.word, "Whole word") { s.word = !s.word }
                    OptionChip(androidx.compose.ui.text.AnnotatedString(".*"), s.regex, "Regular expression") { s.regex = !s.regex }
                    Spacer(Modifier.width(4.dp))
                }
            },
            keyboardOptions = KeyboardOptions(imeAction = androidx.compose.ui.text.input.ImeAction.Search),
        )
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.horizontalScroll(rememberScrollState())) {
            listOf("Names", "Contents", "Both").forEachIndexed { i, n -> ScopeChip(n, s.scope == i) { s.scope = i } }
            ScopeChip(if (s.moreOpen) "More ▴" else "More ▾", s.moreOpen || s.minSize.isNotEmpty() || s.maxSize.isNotEmpty()) { s.moreOpen = !s.moreOpen }
            if (s.state == "running") TextButton(onClick = { c.stopSearch(t) }) { Text("Stop") }
        }
        if (s.state == "running") LinearProgressIndicator(Modifier.fillMaxWidth())
        if (s.moreOpen) Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(s.minSize, { s.minSize = it.filter(Char::isDigit) }, label = { Text("Min bytes") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
            Spacer(Modifier.width(8.dp))
            OutlinedTextField(s.maxSize, { s.maxSize = it.filter(Char::isDigit) }, label = { Text("Max bytes") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
            Checkbox(s.hidden, { s.hidden = it }); Text("Hidden")
        }
    }
}
