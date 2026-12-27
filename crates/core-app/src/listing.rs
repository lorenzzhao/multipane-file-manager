//! Sorting and wording of a folder listing, independent of the toolkit that shows it.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Sortable columns in the order they are shown; the names are the ones stored in the session.
pub const SORT_COLUMNS: [&str; 3] = ["name", "size", "modified"];

/// The session text of a sort order: "name", "size" or "modified", plus ":desc".
pub fn sort_key(column: usize, descending: bool) -> String {
    let name = SORT_COLUMNS.get(column).copied().unwrap_or("name");
    if descending { format!("{name}:desc") } else { name.to_owned() }
}

/// Reads a text written by `sort_key` into (column, descending); `None` for anything unknown.
pub fn parse_sort_key(key: &str) -> Option<(usize, bool)> {
    let (name, descending) = key.strip_suffix(":desc").map_or((key, false), |n| (n, true));
    SORT_COLUMNS.iter().position(|c| *c == name).map(|column| (column, descending))
}

/// What the sort order needs to know about one row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// A folder, or something that opens like one (a share of a server).
    pub folder: bool,
    pub name: String,
    pub size: i64,
    /// Modification time in seconds since the epoch.
    pub modified: Option<i64>,
}

/// Orders two rows by column 0 (name), 1 (size) or 2 (modified). Folders stay before files in
/// both directions; ties fall back to the name, ascending.
pub fn compare_rows(a: &Row, b: &Row, column: usize, descending: bool) -> Ordering {
    let by_name = |a: &Row, b: &Row| a.name.to_lowercase().cmp(&b.name.to_lowercase());
    let key = match column {
        // Folders have no size: they keep the name order.
        1 if !a.folder && !b.folder => Some(a.size.cmp(&b.size)),
        2 => Some(a.modified.cmp(&b.modified)),
        _ => None,
    };
    let key = match key {
        Some(order) if descending => order.reverse(),
        Some(order) => order,
        None if column == 0 && descending => by_name(a, b).reverse(),
        None => Ordering::Equal,
    };
    b.folder.cmp(&a.folder).then(key).then_with(|| by_name(a, b))
}

/// What the listing compares about an entry: (is a folder, size, modified in seconds). The size
/// and time of folders are left 0.
pub type EntryKey = (bool, i64, i64);

/// The entries of `dir` on disk as name -> (is a folder, size, modified in seconds); the size and
/// time of folders are left 0, like the list compares them.
pub fn disk_listing(dir: &Path) -> Option<HashMap<String, EntryKey>> {
    let mut entries = HashMap::new();
    for entry in std::fs::read_dir(core_tools::address::listing_path(dir)).ok()? {
        let entry = entry.ok()?;
        let Some(meta) = std::fs::metadata(entry.path()).ok().or_else(|| entry.metadata().ok()) else { continue };
        let value = if meta.is_dir() {
            (true, 0, 0)
        } else {
            let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
            (false, meta.len() as i64, modified)
        };
        entries.insert(entry.file_name().to_string_lossy().into_owned(), value);
    }
    Some(entries)
}

/// How the rows shown differ from what is on disk.
#[derive(Debug, PartialEq, Eq)]
pub struct Diff {
    /// The same names, each of the same kind (folder or not).
    pub same_names: bool,
    /// Rows (by position) whose size or time changed, with the values now on disk.
    pub stale: Vec<(usize, EntryKey)>,
}

/// Compares the rows `shown` (position, name, key) with `disk`.
pub fn diff_listing(shown: &[(usize, String, EntryKey)], disk: &HashMap<String, EntryKey>) -> Diff {
    let mut stale = Vec::new();
    let mut names: HashMap<&str, EntryKey> = HashMap::new();
    for (pos, name, key) in shown {
        if disk.get(name).is_some_and(|d| d != key && d.0 == key.0) {
            stale.push((*pos, disk[name]));
        }
        names.insert(name, *key);
    }
    let same_names = names.len() == disk.len() && names.iter().all(|(n, k)| disk.get(*n).is_some_and(|d| d.0 == k.0));
    Diff { same_names, stale }
}

/// The name of the folder inside `target` that leads to `left`, if `left` is somewhere below `target`.
pub fn child_towards(target: &Path, left: &Path) -> Option<String> {
    let below = left.strip_prefix(target).ok()?;
    below.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned())
}

/// The row to focus after deleting `deleted` from a list that showed `rows` (in this order) and now
/// shows `present`: the nearest remaining row before the first one that is gone, else the next one
/// after it. `None` if nothing is gone or nothing remains.
pub fn focus_after_delete<'a>(rows: &'a [String], deleted: &HashSet<String>, present: &HashSet<String>) -> Option<&'a str> {
    let first = rows.iter().position(|r| deleted.contains(r) && !present.contains(r))?;
    let stays = |r: &&String| present.contains(*r) && !deleted.contains(*r);
    rows[..first].iter().rev().find(stays).or_else(|| rows[first..].iter().find(stays)).map(String::as_str)
}

/// The text of a tab: the whole address if `full`, else the folder name.
pub fn tab_caption(shown: &str, full: bool, windows: bool) -> String {
    if full { shown.to_owned() } else { folder_name_of(shown, windows) }
}

/// The last folder name of a shown address (`/a/b` gives `b`, `smb://srv/share` gives `share`;
/// on Windows also `C:\a\b` gives `b`, `C:\` stays `C:\`).
pub fn folder_name_of(shown: &str, windows: bool) -> String {
    let sep = |c: char| c == '/' || (windows && c == '\\');
    let trimmed = shown.trim_end_matches(sep);
    let name = trimmed.rsplit(sep).next().unwrap_or("");
    if windows && trimmed.len() == 2 && trimmed.ends_with(':') {
        return format!("{trimmed}\\");
    }
    if name.is_empty() || trimmed.ends_with(':') { "/".to_owned() } else { name.to_owned() }
}

/// "42 items, 86 GB free" or "3 of 42 selected, 12.4 MB, 86 GB free". `size` writes a byte count.
pub fn status_text(items: u32, selected: u32, bytes: u64, free: Option<u64>, size: &dyn Fn(u64) -> String) -> String {
    let mut parts = Vec::new();
    if selected > 0 {
        let mut text = format!("{selected} of {items} selected");
        if bytes > 0 {
            text.push_str(&format!(", {}", size(bytes)));
        }
        parts.push(text);
    } else {
        parts.push(format!("{items} item{}", if items == 1 { "" } else { "s" }));
    }
    if let Some(free) = free {
        parts.push(format!("{} free", size(free)));
    }
    parts.join(", ")
}

/// A byte count in decimal units ("999 bytes", "1.5 kB", "12.4 MB"), like GLib writes it.
pub fn format_size(bytes: u64) -> String {
    if bytes == 1 {
        return "1 byte".to_owned();
    }
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut value = bytes as f64;
    let mut unit = "";
    for next in ["kB", "MB", "GB", "TB", "PB", "EB"] {
        value /= 1000.0;
        unit = next;
        if value < 1000.0 {
            break;
        }
    }
    format!("{value:.1} {unit}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(folder: bool, name: &str, size: i64, modified: Option<i64>) -> Row {
        Row { folder, name: name.into(), size, modified }
    }

    #[test]
    fn the_sort_key_round_trips() {
        assert_eq!(sort_key(0, false), "name");
        assert_eq!(sort_key(2, true), "modified:desc");
        assert_eq!(sort_key(9, false), "name");
        for column in 0..3 {
            for descending in [false, true] {
                assert_eq!(parse_sort_key(&sort_key(column, descending)), Some((column, descending)));
            }
        }
        assert_eq!(parse_sort_key("colour"), None);
    }

    #[test]
    fn folders_stay_first_in_both_directions() {
        let dir = row(true, "zeta", 0, Some(1));
        let file = row(false, "alpha", 5, Some(9));
        for column in 0..3 {
            for descending in [false, true] {
                assert_eq!(compare_rows(&dir, &file, column, descending), Ordering::Less);
                assert_eq!(compare_rows(&file, &dir, column, descending), Ordering::Greater);
            }
        }
    }

    #[test]
    fn columns_order_by_name_size_and_time_with_the_name_as_tie_break() {
        let a = row(false, "B", 10, Some(5));
        let b = row(false, "a", 20, Some(5));
        assert_eq!(compare_rows(&a, &b, 0, false), Ordering::Greater, "case-insensitive name");
        assert_eq!(compare_rows(&a, &b, 0, true), Ordering::Less);
        assert_eq!(compare_rows(&a, &b, 1, false), Ordering::Less);
        assert_eq!(compare_rows(&a, &b, 1, true), Ordering::Greater);
        assert_eq!(compare_rows(&a, &b, 2, true), Ordering::Greater, "equal times: name ascending");
    }

    #[test]
    fn tab_captions_follow_the_setting_and_the_platform() {
        assert_eq!(tab_caption("/home/me/docs", false, false), "docs");
        assert_eq!(tab_caption("/home/me/docs", true, false), "/home/me/docs");
        assert_eq!(folder_name_of(r"C:\Users\me\docs", true), "docs");
        assert_eq!(folder_name_of(r"C:\Users\me\docs\", true), "docs");
        assert_eq!(folder_name_of(r"C:\", true), r"C:\");
        assert_eq!(folder_name_of(r"\\srv\share\dir", true), "dir");
        assert_eq!(folder_name_of("D:/data/x", true), "x");
        assert_eq!(folder_name_of(r"/tmp/a\b", false), r"a\b");
        assert_eq!(folder_name_of("/", false), "/");
        assert_eq!(folder_name_of("smb://srv/share", false), "share");
        assert_eq!(folder_name_of("smb://srv/", false), "srv");
    }

    #[test]
    fn the_status_line_names_items_selection_and_free_space() {
        assert_eq!(status_text(42, 0, 0, None, &format_size), "42 items");
        assert_eq!(status_text(1, 0, 0, None, &format_size), "1 item");
        assert_eq!(status_text(42, 3, 12_400_000, Some(86_000_000_000), &format_size), "3 of 42 selected, 12.4 MB, 86.0 GB free");
    }

    #[test]
    fn sizes_use_decimal_units() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(1), "1 byte");
        assert_eq!(format_size(999), "999 bytes");
        assert_eq!(format_size(1000), "1.0 kB");
        assert_eq!(format_size(1_500_000), "1.5 MB");
    }

    #[test]
    fn a_listing_diff_finds_changed_rows_and_changed_names() {
        let shown = vec![(0, "a".to_owned(), (false, 10, 100)), (1, "d".to_owned(), (true, 0, 0))];
        let mut disk: HashMap<String, EntryKey> = HashMap::from([("a".into(), (false, 10, 100)), ("d".into(), (true, 0, 0))]);
        assert_eq!(diff_listing(&shown, &disk), Diff { same_names: true, stale: vec![] });
        disk.insert("a".into(), (false, 20, 200));
        assert_eq!(diff_listing(&shown, &disk), Diff { same_names: true, stale: vec![(0, (false, 20, 200))] });
        disk.insert("new".into(), (false, 1, 1));
        assert!(!diff_listing(&shown, &disk).same_names);
        disk.remove("new");
        disk.insert("d".into(), (false, 5, 5));
        assert!(!diff_listing(&shown, &disk).same_names, "a folder became a file");
    }

    #[test]
    fn the_disk_listing_reads_names_kinds_and_sizes() {
        let dir = std::env::temp_dir().join(format!("mpfm-disk-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("f.txt"), "12345").unwrap();
        let listing = disk_listing(&dir).unwrap();
        assert_eq!(listing["sub"], (true, 0, 0));
        assert!(listing["f.txt"].0 == false && listing["f.txt"].1 == 5);
        assert!(disk_listing(&dir.join("missing")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn going_up_finds_the_folder_that_was_left() {
        let child = |a: &str, b: &str| child_towards(Path::new(a), Path::new(b));
        assert_eq!(child("/a", "/a/b"), Some("b".to_owned()));
        assert_eq!(child("/", "/a/b/c"), Some("a".to_owned()));
        assert_eq!(child("/a", "/a"), None);
        assert_eq!(child("/a", "/ab/c"), None);
    }

    #[test]
    fn after_deleting_the_row_before_gets_the_focus() {
        let rows: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<HashSet<String>>();
        assert_eq!(focus_after_delete(&rows, &set(&["c"]), &set(&["a", "b", "d"])), Some("b"));
        assert_eq!(focus_after_delete(&rows, &set(&["b", "d"]), &set(&["a", "c"])), Some("a"));
        // The first row has none before it: the next one that stays.
        assert_eq!(focus_after_delete(&rows, &set(&["a", "b"]), &set(&["c", "d"])), Some("c"));
        // One of the two could not be deleted.
        assert_eq!(focus_after_delete(&rows, &set(&["b", "c"]), &set(&["a", "b", "d"])), Some("a"));
        assert_eq!(focus_after_delete(&rows, &set(&["c"]), &set(&["a", "b", "c", "d"])), None);
        assert_eq!(focus_after_delete(&rows, &set(&["a", "b", "c", "d"]), &set(&[])), None);
    }
}
