package de.lolle.mpfm

import android.content.Intent
import android.content.res.Configuration
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.compose.ui.platform.LocalLifecycleOwner
import kotlinx.coroutines.delay
import java.io.File

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Native.init(filesDir.path, filesDir.resolve("config").path, cacheDir.path)
        setContent { MaterialTheme { Root(this) } }
    }
}

/** True once the app may read and write all shared storage with plain file paths. */
fun hasAllFilesAccess(): Boolean =
    Build.VERSION.SDK_INT < Build.VERSION_CODES.R || Environment.isExternalStorageManager()

@Composable
fun Root(activity: ComponentActivity) {
    var granted by remember { mutableStateOf(hasAllFilesAccess()) }
    val owner = LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val obs = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) granted = hasAllFilesAccess() }
        owner.lifecycle.addObserver(obs)
        onDispose { owner.lifecycle.removeObserver(obs) }
    }
    if (!granted) {
        Column(Modifier.fillMaxSize().systemBarsPadding().padding(24.dp), verticalArrangement = Arrangement.Center) {
            Text("Multipane needs access to all files to copy, move and delete them.", style = MaterialTheme.typography.titleMedium)
            Spacer(Modifier.height(16.dp))
            Button(onClick = {
                activity.startActivity(
                    Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${activity.packageName}"))
                )
            }) { Text("Open settings") }
        }
    } else {
        Panes(Environment.getExternalStorageDirectory())
    }
}

class PaneState(val root: File) {
    var dir by mutableStateOf(root)
    var entries by mutableStateOf(listOf<Entry>())
    var selected by mutableStateOf(setOf<String>())
    var error by mutableStateOf<String?>(null)

    fun reload() {
        val raw = Native.listDir(dir.path, 0, 0)
        error = if (raw.startsWith("!")) raw.drop(1) else null
        entries = parseListing(raw)
        selected = selected.filter { n -> entries.any { it.name == n } }.toSet()
    }

    fun open(sub: File) { dir = sub; selected = emptySet(); reload() }
    fun up(): Boolean { if (dir == root) return false; open(dir.parentFile ?: root); return true }
    fun paths() = selected.joinToString("\n") { File(dir, it).path }
}

@Composable
fun Panes(root: File) {
    val panes = remember { listOf(PaneState(root), PaneState(root)) }
    var focus by remember { mutableIntStateOf(0) }
    var tasks by remember { mutableStateOf(listOf<TaskInfo>()) }
    var confirmDelete by remember { mutableStateOf(false) }
    val cfg = LocalConfiguration.current
    val landscape = cfg.orientation == Configuration.ORIENTATION_LANDSCAPE
    val phone = cfg.smallestScreenWidthDp < 600

    LaunchedEffect(Unit) { panes.forEach { it.reload() } }
    LaunchedEffect(Unit) {
        var done = 0
        while (true) {
            tasks = parseTasks(Native.pollTasks())
            val now = tasks.count { it.state == "done" }
            if (now != done) { done = now; panes.forEach { it.reload() } }
            delay(100)
        }
    }
    BackHandler(enabled = !panes[focus].let { it.dir == it.root }) { panes[focus].up() }

    // On a phone the focused pane gets the bigger part; a tablet keeps both equal.
    val big = if (phone) 0.68f else 0.5f
    val w0 by animateFloatAsState(if (focus == 0) big else 1f - big, label = "w0")
    val w1 = 1f - w0

    // The source is the pane that holds the selection (the focused one if both do); the other one is the target,
    // so the target can be focused and navigated without losing the selection.
    val srcIndex = if (panes[focus].selected.isNotEmpty() || panes[1 - focus].selected.isEmpty()) focus else 1 - focus
    val src = panes[srcIndex]
    val dst = panes[1 - srcIndex]
    fun run(kind: Int) {
        if (src.selected.isEmpty()) return
        Native.submit(kind, src.paths(), dst.dir.path)
        src.selected = emptySet()
    }

    Column(Modifier.fillMaxSize().systemBarsPadding().padding(6.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            val on = src.selected.isNotEmpty()
            Button(onClick = { run(0) }, enabled = on) { Text("Copy") }
            Button(onClick = { run(1) }, enabled = on) { Text("Move") }
            Button(onClick = { confirmDelete = true }, enabled = on) { Text("Delete") }
        }
        tasks.filter { it.state == "running" || it.state == "waiting" || it.state == "failed" }.forEach {
            Text("${it.title}: ${it.state} ${it.text}", style = MaterialTheme.typography.bodySmall)
            if (it.state == "running") LinearProgressIndicator(progress = { it.fraction }, modifier = Modifier.fillMaxWidth())
        }
        val pane0: @Composable (Modifier) -> Unit = { PaneView(panes[0], focus == 0, { focus = 0 }, it) }
        val pane1: @Composable (Modifier) -> Unit = { PaneView(panes[1], focus == 1, { focus = 1 }, it) }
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

    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("Delete ${src.selected.size} item(s)?") },
            text = { Text("This cannot be undone.") },
            confirmButton = { TextButton(onClick = { confirmDelete = false; run(2) }) { Text("Delete") } },
            dismissButton = { TextButton(onClick = { confirmDelete = false }) { Text("Cancel") } },
        )
    }
}

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun PaneView(p: PaneState, focused: Boolean, onFocus: () -> Unit, modifier: Modifier) {
    val accent = MaterialTheme.colorScheme.primary
    Column(
        modifier
            .border(if (focused) 2.dp else 1.dp, if (focused) accent else MaterialTheme.colorScheme.outlineVariant)
            .clickable(onClick = onFocus)
    ) {
        Text(
            p.dir.path, style = MaterialTheme.typography.labelMedium, maxLines = 1,
            modifier = Modifier.fillMaxWidth().background(if (focused) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surfaceVariant).padding(6.dp),
        )
        p.error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(6.dp)) }
        LazyColumn(Modifier.weight(1f)) {
            if (p.dir != p.root) item {
                Text("📁 ..", Modifier.fillMaxWidth().clickable { onFocus(); p.up() }.padding(10.dp))
            }
            items(p.entries, key = { it.name }) { e ->
                val sel = e.name in p.selected
                Text(
                    (if (e.folder) "📁 " else "📄 ") + e.name + if (e.folder) "" else "   ${formatSize(e.size)}",
                    Modifier.fillMaxWidth()
                        .background(if (sel) MaterialTheme.colorScheme.secondaryContainer else androidx.compose.ui.graphics.Color.Transparent)
                        .combinedClickable(
                            onLongClick = { onFocus(); p.selected = if (sel) p.selected - e.name else p.selected + e.name },
                            onClick = {
                                onFocus()
                                if (e.folder && p.selected.isEmpty()) p.open(File(p.dir, e.name))
                                else p.selected = if (sel) p.selected - e.name else p.selected + e.name
                            },
                        )
                        .padding(10.dp),
                    maxLines = 1,
                )
            }
        }
    }
}

fun formatSize(b: Long): String = when {
    b < 1000 -> "$b B"
    b < 1_000_000 -> "%.1f kB".format(b / 1e3)
    b < 1_000_000_000 -> "%.1f MB".format(b / 1e6)
    else -> "%.1f GB".format(b / 1e9)
}
