package de.lolle.mpfm

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.io.File

sealed class Dlg {
    data object MkDir : Dlg()
    data object Rename : Dlg()
    data object Delete : Dlg()
    data object Compare : Dlg()
    data object Bookmarks : Dlg()
    data object Servers : Dlg()
    data object Sessions : Dlg()
    data object Settings : Dlg()
    data object Tasks : Dlg()
    data object About : Dlg()
    data object Privacy : Dlg()
    data class Viewer(val path: String) : Dlg()
    data class Result(val title: String, val text: String) : Dlg()
}

@Composable
fun TextDialog(title: String, initial: String, label: String, onClose: () -> Unit, onOk: (String) -> String) {
    // The stem of a file name is preselected, so renaming keeps the extension.
    val stem = initial.lastIndexOf('.').let { if (it > 0) it else initial.length }
    var text by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(initial, androidx.compose.ui.text.TextRange(0, stem))) }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = {
            Column {
                // A long name wraps over up to six lines, so all of it is visible and the cursor can reach every part.
                OutlinedTextField(text, { text = it.copy(text = it.text.replace("\n", "")); error = "" }, label = { Text(label) }, maxLines = 6)
                if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = { TextButton(onClick = { error = onOk(text.text); if (error.isEmpty()) onClose() }) { Text("OK") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}

@Composable
fun InfoDialog(title: String, text: String, mono: Boolean = false, onClose: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(text, fontFamily = if (mono) FontFamily.Monospace else FontFamily.Default, style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun ConflictDialog(p: PendingOp, onChoose: (Int?) -> Unit) {
    AlertDialog(
        onDismissRequest = { onChoose(null) },
        title = { Text("${p.conflicts.size} item(s) already exist") },
        text = { Text(p.conflicts.take(8).joinToString("\n") + if (p.conflicts.size > 8) "\n…" else "") },
        confirmButton = {
            Column(horizontalAlignment = androidx.compose.ui.Alignment.End) {
                TextButton(onClick = { onChoose(2) }) { Text("Keep both") }
                TextButton(onClick = { onChoose(0) }) { Text("Skip") }
                TextButton(onClick = { onChoose(1) }) { Text("Overwrite") }
            }
        },
        dismissButton = { TextButton(onClick = { onChoose(null) }) { Text("Cancel") } },
    )
}

@Composable
fun DeleteDialog(c: Controller, onClose: () -> Unit) {
    val (title, detail) = remember { c.deletePrompt() }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = { Text(detail) },
        confirmButton = { TextButton(onClick = { onClose(); c.deleteSelected() }) { Text("Delete") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
    )
}

@Composable
fun TasksDialog(c: Controller, onClose: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Tasks") },
        text = {
            if (c.tasks.isEmpty() && c.xfers.isEmpty()) Text("No tasks")
            else LazyColumn {
                items(c.xfers.reversed(), key = { "x" + System.identityHashCode(it) }) { j ->
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                        Text("${j.title}: ${j.state} ${j.text}")
                        if (j.state == "running") LinearProgressIndicator(progress = { j.fraction }, modifier = Modifier.fillMaxWidth())
                        if (j.active) TextButton(onClick = { j.cancel = true }) { Text("Cancel") }
                    }
                }
                items(c.tasks.reversed(), key = { it.id }) { t ->
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                        Text("${t.title}: ${t.state} ${t.text}")
                        if (t.state == "running") LinearProgressIndicator(progress = { t.fraction }, modifier = Modifier.fillMaxWidth())
                        if (t.active) TextButton(onClick = { nat("cancel", t.id) }) { Text("Cancel") }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { nat("clear_finished"); c.xfers.removeAll { !it.active }; c.poll() }) { Text("Clear finished") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun SettingsDialog(c: Controller, onAbout: () -> Unit, onPrivacy: () -> Unit, onClose: () -> Unit) {
    @Composable fun row(label: String, key: String, on: Boolean, set: (Boolean) -> Unit = { c.setSetting(key, it) }) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            Text(label, Modifier.weight(1f))
            Switch(on, set)
        }
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Settings") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                row("Show hidden files", "show_hidden", c.showHidden)
                row("Wrap long file names", "wrap_names", c.wrapNames, c::changeWrapNames)
                row("Verify after copy (SHA-256)", "verify_after_copy", c.verify)
                row("Restore folders and tabs at start", "restore_session", c.restore)
                row("Remove finished tasks automatically", "auto_clear_finished", c.autoClear)
                TextButton(onClick = onAbout, modifier = Modifier.heightIn(min = 48.dp)) { Text("About and licences…") }
                TextButton(onClick = onPrivacy, modifier = Modifier.heightIn(min = 48.dp)) { Text("Privacy policy…") }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun CompareDialog(c: Controller, onClose: () -> Unit) {
    val left = c.panes[0].tab.dir
    val right = c.panes[1].tab.dir
    var byContent by remember { mutableStateOf(false) }
    var diffs by remember { mutableStateOf<List<List<String>>?>(null) }
    var busy by remember { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Compare folders") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text("Left: ${left.path}\nRight: ${right.path}", style = MaterialTheme.typography.bodySmall)
                Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically, modifier = Modifier.heightIn(min = 48.dp)) {
                    Checkbox(byContent, { byContent = it }); Text("Compare file contents")
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                diffs?.let { d ->
                    Text(if (d.isEmpty()) "The folders are identical." else "${d.size} difference(s). Sync copies newer and missing files; it never deletes.")
                    d.take(300).forEach { f -> Text("${f[0]}: ${f[1]}", style = MaterialTheme.typography.bodySmall) }
                    if (d.isNotEmpty()) Row {
                        TextButton(onClick = { c.runTool("sync", left.path, right.path, 0); onClose() }) { Text("Sync left → right") }
                        TextButton(onClick = { c.runTool("sync", left.path, right.path, 1); onClose() }) { Text("Sync right → left") }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy, onClick = {
                busy = true
                c.runTool("compare", left.path, right.path, if (byContent) 1 else 0) {
                    diffs = it.lines().filter { l -> l.isNotEmpty() }.map { l -> l.split('\t') }; busy = false
                }
            }) { Text("Compare") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun ViewerDialog(path: String, onClose: () -> Unit) {
    val raw = remember { nat("preview", path, 65536) }
    val body = if (isError(raw)) errorText(raw) else raw.substringAfter('\n')
    val head = if (isError(raw)) "" else if (raw[0] == 'H') "Hex view" else "Text"
    val trunc = !isError(raw) && raw.getOrNull(1) == '1'
    InfoDialog("${File(path).name} ${if (head.isNotEmpty()) "($head${if (trunc) ", cut" else ""})" else ""}", body, mono = true, onClose = onClose)
}

@Composable
fun BookmarksDialog(c: Controller, onClose: () -> Unit) {
    var tick by remember { mutableIntStateOf(0) }
    val folders = remember(tick) { c.bookmarks("f") }
    val pairs = remember(tick) { c.bookmarks("p") }
    var pairName by remember { mutableStateOf<String?>(null) }
    if (pairName != null) {
        TextDialog("Bookmark both panes", "", "Name", { pairName = null }) { n ->
            if (n.isBlank()) "Name needed" else { nat("bm", "add_pair", n, c.panes[0].tab.dir.path, c.panes[1].tab.dir.path); tick++; "" }
        }
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Bookmarks") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                val here = c.isBookmarked(c.tab)
                TextButton(onClick = { c.toggleBookmark(c.tab); tick++ }) { Text(if (here) "★ Remove this folder" else "☆ Bookmark this folder") }
                TextButton(onClick = { pairName = "" }) { Text("Bookmark both panes…") }
                Text("Folders", style = MaterialTheme.typography.labelLarge)
                folders.forEach { f ->
                    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                        Text(f[0], Modifier.weight(1f).heightIn(min = 48.dp).clickable { c.go(c.tab, File(f[0])); onClose() }.padding(vertical = 12.dp), style = MaterialTheme.typography.bodySmall)
                        TextButton(onClick = { nat("bm", "remove", f[0]); tick++ }) { Text("✕") }
                    }
                }
                Text("Pane pairs", style = MaterialTheme.typography.labelLarge)
                pairs.forEach { p ->
                    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                        Text(p[0], Modifier.weight(1f).heightIn(min = 48.dp).clickable {
                            c.go(c.panes[0].tab, File(p[1])); c.go(c.panes[1].tab, File(p[2])); onClose()
                        }.padding(vertical = 12.dp))
                        TextButton(onClick = { nat("bm", "remove_pair", p[0]); tick++ }) { Text("✕") }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun SessionsDialog(c: Controller, onClose: () -> Unit) {
    var tick by remember { mutableIntStateOf(0) }
    val names = remember(tick) { c.savedSessions() }
    var saving by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf<String?>(null) }
    if (saving) TextDialog("Save the current layout", "", "Name", { saving = false }) { n -> val e = c.saveNamed(n); tick++; e }
    renaming?.let { old -> TextDialog("Rename session", old, "Name", { renaming = null }) { n -> val e = c.renameNamed(old, n); tick++; e } }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Sessions") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                TextButton(onClick = { saving = true }) { Text("Save current layout…") }
                if (names.isEmpty()) Text("No saved sessions")
                names.forEach { n ->
                    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                        Text(n, Modifier.weight(1f).heightIn(min = 48.dp).clickable { c.loadNamed(n); onClose() }.padding(vertical = 12.dp))
                        TextButton(onClick = { renaming = n }) { Text("Rename") }
                        TextButton(onClick = { c.removeNamed(n); tick++ }) { Text("✕") }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun AboutDialog(c: Controller, onClose: () -> Unit) = AssetDialog(c, "About and licences", "Multipane File Manager ${BuildConfig.VERSION_NAME} (MIT licence)", "LICENSE", "THIRD_PARTY_NOTICES.md", mono = true, onClose = onClose)

/** Markdown as plain text: wrapped lines joined, so that they fit any screen width, and the marks removed. */
fun plainText(md: String) = md
    .replace(Regex("""(?<=[^\n])\n {0,2}(?=[^\s#-])"""), " ")
    .replace(Regex("(?m)^#+ (.*)$")) { it.groupValues[1].uppercase() }
    .replace(Regex("(?m)^- "), "• ").replace(Regex("(?m)^---$"), "").replace("**", "").replace("`", "")

/** Shows text files that ship with the app, one after the other. */
@Composable
fun AssetDialog(c: Controller, title: String, head: String, vararg files: String, mono: Boolean = false, onClose: () -> Unit) {
    val lines = remember(title) {
        (listOf(head).filter { it.isNotEmpty() } + files.map { n -> c.context.assets.open(n).bufferedReader().use { it.readText() } }).joinToString("\n\n")
            .let { if (mono) it else plainText(it) }.lines()
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = {
            LazyColumn {
                items(lines.size) { i -> Text(lines[i], style = MaterialTheme.typography.bodySmall, fontFamily = if (mono) FontFamily.Monospace else null) }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

/** Login for a server. Connect saves it in the server list; Save only stores it. An empty user means guest. */
@Composable
fun SmbDialog(c: Controller, ask: SmbAddress) {
    val saved = remember(ask) { c.servers.firstOrNull { it.host.equals(ask.host, true) } }
    var host by remember { mutableStateOf(ask.host) }
    var domain by remember { mutableStateOf(saved?.domain.orEmpty()) }
    var user by remember { mutableStateOf(saved?.user.orEmpty()) }
    var pass by remember { mutableStateOf(saved?.password.orEmpty()) }
    var keep by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf(c.smbError) }
    fun login() = SmbLogin(host.trim(), domain.trim(), user.trim(), if (keep) pass else "")
    fun connect() {
        if (host.isBlank()) { error = "Enter the server name or address"; return }
        busy = true; error = ""
        c.smbConnect(login(), ask.path, ask.share) { e -> busy = false; error = e ?: "" }
    }
    AlertDialog(
        onDismissRequest = { if (!busy) c.smbAsk = null },
        title = { Text("Server") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                OutlinedTextField(host, { host = it }, singleLine = true, label = { Text("Server (host or address)") }, enabled = !busy)
                OutlinedTextField(user, { user = it }, singleLine = true, label = { Text("User (empty = guest)") }, enabled = !busy)
                OutlinedTextField(pass, { pass = it }, singleLine = true, label = { Text("Password") }, enabled = !busy,
                    visualTransformation = androidx.compose.ui.text.input.PasswordVisualTransformation(),
                    keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(keyboardType = androidx.compose.ui.text.input.KeyboardType.Password, imeAction = androidx.compose.ui.text.input.ImeAction.Go),
                    keyboardActions = androidx.compose.foundation.text.KeyboardActions(onGo = { connect() }))
                OutlinedTextField(domain, { domain = it }, singleLine = true, label = { Text("Domain / workgroup (optional)") }, enabled = !busy)
                Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                    Checkbox(keep, { keep = it }, enabled = !busy)
                    Text("Remember the password (encrypted on this device)", style = MaterialTheme.typography.bodySmall)
                }
                if (busy) Text("Connecting…", style = MaterialTheme.typography.bodySmall)
                if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            Row {
                TextButton(onClick = { if (host.isNotBlank()) { c.saveServer(login()); c.smbAsk = null } else error = "Enter the server name or address" }, enabled = !busy) { Text("Save") }
                TextButton(onClick = { connect() }, enabled = !busy) { Text("Connect") }
            }
        },
        dismissButton = { TextButton(onClick = { c.smbAsk = null }, enabled = !busy) { Text("Cancel") } },
    )
}

/** The configured servers: open, edit or remove each, or add one. */
@Composable
fun ServersDialog(c: Controller, onClose: () -> Unit) {
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Servers") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                if (c.servers.isEmpty()) Text("No servers yet. Type smb://server in the address line or add one here.", style = MaterialTheme.typography.bodySmall)
                c.servers.forEach { sv ->
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).clickable { onClose(); c.openServer(sv.host) }) {
                            Text("smb://${sv.host}", maxLines = 1)
                            Text(if (sv.user.isEmpty()) "guest" else sv.user, style = MaterialTheme.typography.bodySmall)
                        }
                        TextButton(onClick = { onClose(); c.smbTab = c.tab; c.smbError = ""; c.smbAsk = SmbAddress(sv.host, "", "") }) { Text("Edit") }
                        TextButton(onClick = { c.removeServer(sv.host) }) { Text("Remove") }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { onClose(); c.connectDialog() }) { Text("Add server…") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun JobDialog(j: XferJob) {
    AlertDialog(
        onDismissRequest = { j.hidden = true },
        title = { Text(j.title) },
        text = { Column { Text(j.text, maxLines = 1); Spacer(Modifier.height(8.dp)); LinearProgressIndicator(progress = { j.fraction }, modifier = Modifier.fillMaxWidth()) } },
        confirmButton = { TextButton(onClick = { j.hidden = true }) { Text("Hide") } },
        dismissButton = { TextButton(onClick = { j.cancel = true; j.hidden = true }) { Text("Cancel") } },
    )
}
