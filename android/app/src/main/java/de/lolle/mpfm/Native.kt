package de.lolle.mpfm

/** The Rust core (crates/android-bridge). Text results: one line per item, fields split by a tab. */
object Native {
    init { System.loadLibrary("android_bridge") }

    external fun init(home: String, config: String, cache: String)
    external fun listDir(dir: String, column: Int, descending: Int): String
    /** kind: 0 copy, 1 move, 2 delete; sources are newline separated. Returns the task id. */
    external fun submit(kind: Int, sources: String, dest: String): Long
    external fun cancel(id: Long)
    external fun pollTasks(): String
}

data class Entry(val name: String, val folder: Boolean, val size: Long, val modified: Long)
data class TaskInfo(val id: Long, val state: String, val fraction: Float, val title: String, val text: String)

fun parseListing(text: String): List<Entry> =
    text.lines().filter { it.isNotEmpty() && !it.startsWith("!") }.map {
        val f = it.split('\t')
        Entry(f[0], f[1] == "d", f[2].toLong(), f[3].toLong())
    }

fun parseTasks(text: String): List<TaskInfo> =
    text.lines().filter { it.isNotEmpty() }.map {
        val f = it.split('\t')
        TaskInfo(f[0].toLong(), f[1], f[2].toFloat(), f[3], f.getOrElse(4) { "" })
    }
