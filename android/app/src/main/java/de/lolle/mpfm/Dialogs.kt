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
    data object Find : Dlg()
    data object Compare : Dlg()
    data object MultiRename : Dlg()
    data object Bookmarks : Dlg()
    data object Servers : Dlg()
    data object Sessions : Dlg()
    data object Settings : Dlg()
    data object Tasks : Dlg()
    data object About : Dlg()
    data class Viewer(val path: String) : Dlg()
    data class Result(val title: String, val text: String) : Dlg()
}

@Composable
fun TextDialog(title: String, initial: String, label: String, onClose: () -> Unit, onOk: (String) -> String) {
    var text by remember { mutableStateOf(initial) }
    var error by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text(title) },
        text = {
            Column {
                OutlinedTextField(text, { text = it; error = "" }, label = { Text(label) }, singleLine = true)
                if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = { TextButton(onClick = { error = onOk(text); if (error.isEmpty()) onClose() }) { Text("OK") } },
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
            if (c.tasks.isEmpty()) Text("No tasks")
            else LazyColumn {
                items(c.tasks.reversed(), key = { it.id }) { t ->
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                        Text("${t.title}: ${t.state} ${t.text}")
                        if (t.state == "running") LinearProgressIndicator(progress = { t.fraction }, modifier = Modifier.fillMaxWidth())
                        if (t.active) TextButton(onClick = { nat("cancel", t.id) }) { Text("Cancel") }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { nat("clear_finished"); c.poll() }) { Text("Clear finished") } },
        dismissButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun SettingsDialog(c: Controller, onAbout: () -> Unit, onClose: () -> Unit) {
    @Composable fun row(label: String, key: String, on: Boolean) {
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            Text(label, Modifier.weight(1f))
            Switch(on, { c.setSetting(key, it) })
        }
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Settings") },
        text = {
            Column {
                row("Show hidden files", "show_hidden", c.showHidden)
                row("Verify after copy (SHA-256)", "verify_after_copy", c.verify)
                row("Restore folders and tabs at start", "restore_session", c.restore)
                row("Remove finished tasks automatically", "auto_clear_finished", c.autoClear)
                TextButton(onClick = onAbout, modifier = Modifier.heightIn(min = 48.dp)) { Text("About and licences…") }
            }
        },
        confirmButton = { TextButton(onClick = onClose) { Text("Close") } },
    )
}

@Composable
fun FindDialog(c: Controller, onClose: () -> Unit) {
    var name by remember { mutableStateOf("") }
    var content by remember { mutableStateOf("") }
    var minSize by remember { mutableStateOf("") }
    var maxSize by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<List<String>?>(null) }
    var busy by remember { mutableStateOf(false) }
    val root = c.tab.dir
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Find in ${root.name.ifEmpty { "/" }}") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                OutlinedTextField(name, { name = it }, label = { Text("Name (* and ? allowed)") }, singleLine = true)
                OutlinedTextField(content, { content = it }, label = { Text("Text inside") }, singleLine = true)
                Row {
                    OutlinedTextField(minSize, { minSize = it.filter(Char::isDigit) }, label = { Text("Min bytes") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                    Spacer(Modifier.width(8.dp))
                    OutlinedTextField(maxSize, { maxSize = it.filter(Char::isDigit) }, label = { Text("Max bytes") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth().padding(top = 8.dp))
                results?.let { r ->
                    Text("${r.size} found (tap to open its folder)", Modifier.padding(top = 8.dp))
                    r.take(200).forEach { p ->
                        Text(p.removePrefix(root.path + "/"), Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable {
                            c.go(c.tab, File(p).parentFile ?: root); onClose()
                        }.padding(vertical = 12.dp), style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy, onClick = {
                busy = true
                c.runTool("find", root.path, name, content, 0, minSize, maxSize, if (c.showHidden) 1 else 0) {
                    results = it.lines().filter { l -> l.isNotEmpty() }; busy = false
                }
            }) { Text("Find") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Close") } },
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
fun MultiRenameDialog(c: Controller, onClose: () -> Unit) {
    val t = c.source
    val names = remember { t.selected.sorted() }
    var template by remember { mutableStateOf("[N].[E]") }
    var find by remember { mutableStateOf("") }
    var replace by remember { mutableStateOf("") }
    var start by remember { mutableStateOf("1") }
    var step by remember { mutableStateOf("1") }
    var case by remember { mutableIntStateOf(0) }
    var error by remember { mutableStateOf("") }
    val preview = remember(template, find, replace, start, step, case) {
        nat("mr_preview", template, find, replace, start, step, case, *names.toTypedArray()).lines()
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("Rename ${names.size} items") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                OutlinedTextField(template, { template = it }, label = { Text("Template ([N] name, [E] extension, [C] counter)") })
                OutlinedTextField(find, { find = it }, label = { Text("Find") }, singleLine = true)
                OutlinedTextField(replace, { replace = it }, label = { Text("Replace with") }, singleLine = true)
                Row {
                    OutlinedTextField(start, { start = it.filter(Char::isDigit) }, label = { Text("Start") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                    Spacer(Modifier.width(8.dp))
                    OutlinedTextField(step, { step = it.filter(Char::isDigit) }, label = { Text("Step") }, singleLine = true, modifier = Modifier.weight(1f), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                }
                Row { listOf("Keep case", "lower", "UPPER").forEachIndexed { i, l -> FilterChip(case == i, { case = i }, { Text(l) }, Modifier.padding(end = 6.dp)) } }
                names.forEachIndexed { i, n -> Text("$n → ${preview.getOrElse(i) { "" }}", style = MaterialTheme.typography.bodySmall) }
                if (error.isNotEmpty()) Text(error, color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            TextButton(onClick = {
                val r = nat("mr_apply", t.dir.path, names.size, *names.toTypedArray(), *preview.toTypedArray())
                if (isError(r)) error = errorText(r) else { t.selected = emptySet(); c.reload(t); onClose() }
            }) { Text("Rename") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Cancel") } },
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
    val recent = remember(tick) { c.bookmarks("r") }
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
                Text("Recent", style = MaterialTheme.typography.labelLarge)
                recent.take(15).forEach { f ->
                    Text(f[0], Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable { c.go(c.tab, File(f[0])); onClose() }.padding(vertical = 12.dp), style = MaterialTheme.typography.bodySmall)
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
fun AboutDialog(c: Controller, onClose: () -> Unit) {
    val lines = remember {
        fun asset(n: String) = c.context.assets.open(n).bufferedReader().use { it.readText() }
        ("Multipane File Manager 0.9.4 (MIT licence)\n\n" + asset("LICENSE") + "\n\n" + asset("THIRD_PARTY_NOTICES.md")).lines()
    }
    AlertDialog(
        onDismissRequest = onClose,
        title = { Text("About and licences") },
        text = {
            LazyColumn {
                items(lines.size) { i -> Text(lines[i], style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace) }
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
        onDismissRequest = {},
        title = { Text(j.title) },
        text = { Column { Text(j.text, maxLines = 1); Spacer(Modifier.height(8.dp)); LinearProgressIndicator(progress = { j.fraction }, modifier = Modifier.fillMaxWidth()) } },
        confirmButton = { TextButton(onClick = { j.cancel = true }) { Text("Cancel") } },
    )
}
