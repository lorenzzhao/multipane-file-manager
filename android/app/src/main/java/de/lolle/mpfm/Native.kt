package de.lolle.mpfm

/** The Rust core (crates/android-bridge). One text interface: command + arguments, text result. */
object Native {
    init { System.loadLibrary("android_bridge") }

    external fun init(home: String, config: String, cache: String)
    external fun call(cmd: String, args: String): String
}

/** Calls a core command. Arguments may be empty strings but not the only argument. */
fun nat(cmd: String, vararg args: Any): String = Native.call(cmd, args.joinToString("\u001f"))

data class Entry(val name: String, val folder: Boolean, val size: Long, val modified: Long)
data class TaskInfo(val id: Long, val state: String, val fraction: Float, val title: String, val text: String) {
    val active get() = state == "waiting" || state == "running"
}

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

fun isError(text: String) = text.startsWith("!")
fun errorText(text: String) = text.removePrefix("!")
