package de.lolle.mpfm

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import java.io.File

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Native.init(filesDir.path, filesDir.resolve("config").path, cacheDir.path)
        val root = filesDir.resolve("files").apply { mkdirs() }
        if (root.list().isNullOrEmpty()) {
            root.resolve("Documents").mkdirs()
            root.resolve("hello.txt").writeText("Hello from the Rust core\n")
            root.resolve("Documents/notes.txt").writeText("notes\n".repeat(2000))
        }
        setContent { MaterialTheme { Screen(root) } }
    }
}

@Composable
fun Screen(root: File) {
    var dir by remember { mutableStateOf(root) }
    var entries by remember { mutableStateOf(listOf<Entry>()) }
    var tasks by remember { mutableStateOf(listOf<TaskInfo>()) }

    fun reload() { entries = parseListing(Native.listDir(dir.path, 0, 0)) }
    LaunchedEffect(dir) { reload() }
    LaunchedEffect(Unit) {
        while (true) {
            val before = tasks.count { it.state == "done" }
            tasks = parseTasks(Native.pollTasks())
            if (tasks.count { it.state == "done" } != before) reload()
            delay(100)
        }
    }
    BackHandler(enabled = dir != root) { dir = dir.parentFile ?: root }

    Column(Modifier.fillMaxSize().systemBarsPadding().padding(12.dp)) {
        Text(dir.path, style = MaterialTheme.typography.titleSmall)
        Row(Modifier.padding(vertical = 8.dp)) {
            Button(onClick = {
                val copy = File(dir, "copy").apply { mkdirs() }
                val files = entries.filter { !it.folder }.joinToString("\n") { File(dir, it.name).path }
                if (files.isNotEmpty()) Native.submit(0, files, copy.path)
            }) { Text("Copy files to ./copy") }
        }
        tasks.forEach {
            Text("${it.title} — ${it.state} ${it.text}", style = MaterialTheme.typography.bodySmall)
            if (it.state == "running") LinearProgressIndicator(progress = { it.fraction }, modifier = Modifier.fillMaxWidth())
        }
        HorizontalDivider(Modifier.padding(vertical = 8.dp))
        LazyColumn(Modifier.weight(1f)) {
            items(entries) { e ->
                Text(
                    (if (e.folder) "📁 " else "📄 ") + e.name + if (e.folder) "" else "   ${e.size} B",
                    Modifier.fillMaxWidth().clickable(enabled = e.folder) { dir = File(dir, e.name) }.padding(vertical = 10.dp),
                )
            }
        }
    }
}
