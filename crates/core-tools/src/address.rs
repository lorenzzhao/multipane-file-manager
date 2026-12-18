//! Address bar logic: turning typed text into a path, and completing folder
//! names like a shell does.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Turns text typed into the address bar into an absolute, lexically
/// normalised path: `~` and `~/x` use `home`, relative paths start at `cwd`,
/// `.` and `..` are resolved without touching the file system. `None` for
/// empty input.
pub fn resolve_address(text: &str, cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    resolve_address_for(text, cwd, home, cfg!(windows))
}

/// A path separator: `/`, and `\\` as well on Windows.
fn is_separator(c: char, windows: bool) -> bool {
    c == '/' || (windows && c == '\\')
}

fn resolve_address_for(text: &str, cwd: &Path, home: Option<&Path>, windows: bool) -> Option<PathBuf> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let expanded: PathBuf = if text == "~" {
        home?.to_path_buf()
    } else if let Some(rest) =
        text.strip_prefix("~/").or_else(|| if windows { text.strip_prefix("~\\") } else { None })
    {
        home?.join(rest)
    } else {
        PathBuf::from(text)
    };
    let absolute = if expanded.is_absolute() { expanded } else { cwd.join(expanded) };
    let mut out = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    Some(out)
}

/// The folders that could complete what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The typed text up to and including the last `/` (kept as typed, so
    /// `~/Do` completes to `~/Documents/`).
    pub base: String,
    /// Matching folder names, sorted case-insensitively. Never empty.
    pub candidates: Vec<String>,
    /// Longest prefix shared by all candidates, at least as long as what was typed.
    pub common: String,
}

fn common_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else { return String::new() };
    let mut len = first.chars().count();
    for name in &names[1..] {
        len = len.min(first.chars().zip(name.chars()).take_while(|(a, b)| a == b).count());
    }
    first.chars().take(len).collect()
}

/// Completes the last path component of `text` with folder names.
///
/// Matching is case-sensitive; only if nothing matches that way, case is
/// ignored. Hidden folders are offered when `show_hidden` is set or the typed
/// part starts with a dot. Files are never offered, and neither are server
/// addresses (`sftp://...`). Returns `None` if there is nothing to complete.
pub fn complete_folders(text: &str, cwd: &Path, home: Option<&Path>, show_hidden: bool) -> Option<Completion> {
    if text.contains("://") {
        return None;
    }
    let split = text.rfind(|c| is_separator(c, cfg!(windows))).map_or(0, |i| i + 1);
    let (base, typed) = text.split_at(split);
    let dir = if base.is_empty() { cwd.to_path_buf() } else { resolve_address(base, cwd, home)? };

    let hidden_ok = show_hidden || typed.starts_with('.');
    let folders: Vec<String> = fs::read_dir(&dir)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = fs::metadata(entry.path()).map(|m| m.is_dir()).unwrap_or(false);
            (is_dir && (hidden_ok || !name.starts_with('.'))).then_some(name)
        })
        .collect();

    let mut candidates: Vec<String> = folders.iter().filter(|n| n.starts_with(typed)).cloned().collect();
    if candidates.is_empty() {
        let lower = typed.to_lowercase();
        candidates = folders.into_iter().filter(|n| n.to_lowercase().starts_with(&lower)).collect();
    }
    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by_key(|n| (n.to_lowercase(), n.clone()));
    let mut common = common_prefix(&candidates);
    if common.chars().count() < typed.chars().count() {
        common = typed.to_owned(); // case-insensitive match: do not shorten what was typed
    }
    Some(Completion { base: base.to_owned(), candidates, common })
}

/// Decodes `%XX` escapes (GVfs writes special characters of host and share names that way).
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 0 && bytes.len() >= i + 3 {
            if let Ok(v) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A mounted server location below GVfs' FUSE folder (`/run/user/1000/gvfs/smb-share:server=h,share=s/dir`),
/// split into the server URI without a path (`smb://h/s`) and the path inside it (`/dir`).
fn gvfs_location(path: &Path) -> Option<(String, String, bool)> {
    let parts: Vec<String> = path.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let at = parts.iter().position(|p| p == "gvfs")?;
    let mount = parts.get(at + 1)?;
    let (kind, fields) = mount.split_once(':')?;
    let field = |name: &str| {
        fields.split(',').find_map(|f| f.strip_prefix(name).and_then(|v| v.strip_prefix('='))).map(percent_decode)
    };
    let base = match kind {
        "smb-share" => format!("smb://{}/{}", field("server")?, field("share")?),
        // Phones (MTP) and cameras (PTP) are mounted per device: `mtp:host=<device>`.
        "mtp" | "gphoto2" => format!("{kind}://{}", field("host")?),
        "sftp" | "ftp" => {
            let user = field("user").map(|u| format!("{u}@")).unwrap_or_default();
            let port = field("port").map(|p| format!(":{p}")).unwrap_or_default();
            format!("{kind}://{user}{}{port}", field("host")?)
        }
        _ => return None,
    };
    let rest: Vec<&str> = parts[at + 2..].iter().map(String::as_str).collect();
    let rest = if rest.is_empty() { String::new() } else { format!("/{}", rest.join("/")) };
    Some((base, rest, kind == "smb-share"))
}

/// The server location to mount so that `path`, a folder below GVfs' FUSE folder `gvfs_dir`,
/// exists again (GVfs mounts last only until log-out), with the path below that location: the
/// share `smb://h/s` for SMB, the server or device otherwise. `None` for any other path.
pub fn gvfs_mount_uri(path: &Path, gvfs_dir: &Path) -> Option<(String, PathBuf)> {
    if !is_on_gvfs_mount(path, gvfs_dir) {
        return None;
    }
    let (mut base, rest, is_smb) = gvfs_location(path)?;
    if is_smb {
        base = base.replace(' ', "%20");
        // A share mounted under a user name keeps it: `smb-share:server=h,share=s,user=u`.
        let mount = path.strip_prefix(gvfs_dir).ok()?.components().next()?.as_os_str().to_str()?;
        if let Some(user) = mount.split(',').find_map(|f| f.strip_prefix("user=")) {
            base = base.replacen("smb://", &format!("smb://{user}@"), 1);
        }
    }
    Some((base, PathBuf::from(rest.trim_start_matches('/'))))
}

/// True if `path` is inside a location GVfs shows through its FUSE folder `gvfs_dir` (network
/// shares, phones, cameras). Such locations have no trash: GVfs offers none, and the FUSE folder
/// cannot hold a `.Trash-<uid>` folder.
pub fn is_on_gvfs_mount(path: &Path, gvfs_dir: &Path) -> bool {
    path.strip_prefix(gvfs_dir).is_ok_and(|rest| rest.components().next().is_some())
}

/// The address of share `name` on the server listed at `server` (`smb://server/`). Built by
/// hand: GVfs' `File::child` on a server address answers `smb://server/._name`.
pub fn smb_share_uri(server: &str, name: &str) -> String {
    let encoded: String = name
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("{}/{}", server.trim_end_matches('/'), encoded)
}

/// The path of an `smb://server/share/dir` address below GVfs' FUSE folder `gvfs_dir`
/// (`<gvfs_dir>/smb-share:server=server,share=share/dir`), for when GIO itself has no local path
/// for a mounted share. `None` for other addresses or an address without a share.
pub fn smb_uri_fuse_path(uri: &str, gvfs_dir: &Path) -> Option<PathBuf> {
    let rest = uri.strip_prefix("smb://")?;
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let (server, share) = (parts.next()?, parts.next()?);
    // "user@server" and "server:port" name the same mount as "server".
    let server = percent_decode(server);
    let server = server.rsplit('@').next().unwrap_or(&server).split(':').next().unwrap_or(&server).to_owned();
    let share = percent_decode(share);
    let exact = gvfs_dir.join(format!("smb-share:server={server},share={share}"));
    let mut path = if exact.exists() { exact } else { find_smb_mount_dir(gvfs_dir, &server, &share).unwrap_or(exact) };
    for part in parts {
        path.push(percent_decode(part));
    }
    Some(path)
}

/// The path of a GVfs address below the FUSE folder `gvfs_dir`, for when GIO itself has no local
/// path: `smb://server/share/dir` (see `smb_uri_fuse_path`), and `mtp://device/dir` or
/// `gphoto2://device/dir` (`<gvfs_dir>/mtp:host=device/dir`). `None` for other addresses.
pub fn gvfs_uri_fuse_path(uri: &str, gvfs_dir: &Path) -> Option<PathBuf> {
    if uri.starts_with("smb://") {
        return smb_uri_fuse_path(uri, gvfs_dir);
    }
    let (kind, rest) = uri.split_once("://")?;
    if kind != "mtp" && kind != "gphoto2" {
        return None;
    }
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let host = percent_decode(parts.next()?);
    let mut path = gvfs_dir.join(format!("{kind}:host={host}"));
    for part in parts {
        path.push(percent_decode(part));
    }
    Some(path)
}

/// The folder of the mount of `share` on `server` below `gvfs_dir`, whatever its case or extra
/// fields (`,user=...`, `,domain=...`) are.
fn find_smb_mount_dir(gvfs_dir: &Path, server: &str, share: &str) -> Option<PathBuf> {
    std::fs::read_dir(gvfs_dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let fields = name.strip_prefix("smb-share:")?;
        let field = |key: &str| fields.split(',').find_map(|f| f.strip_prefix(key)).map(str::to_lowercase);
        (field("server=")? == server.to_lowercase() && field("share=")? == share.to_lowercase()).then(|| entry.path())
    })
}

/// How the address bar shows a folder: server locations that are mounted through GVfs appear as
/// their URI (`smb://server/share/dir`) instead of the FUSE path; everything else as the path.
pub fn display_address(path: &Path) -> String {
    match gvfs_location(path) {
        Some((base, rest, _)) => format!("{base}{rest}"),
        None => strip_verbatim(&path.to_string_lossy()),
    }
}

/// `\\?\C:\dir` (the Windows form for paths beyond 260 characters) as `C:\dir`, and
/// `\\?\UNC\srv\share` as `\\srv\share`; anything else unchanged.
pub fn strip_verbatim(text: &str) -> String {
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        text.to_owned()
    }
}

/// The path a folder listing should use. On Windows, paths of `threshold` characters or more get the
/// `\\?\` prefix: without it the system refuses every file whose full name passes 260 characters,
/// and GLib then silently leaves such files out of the list. Elsewhere, and for short paths, the
/// path itself.
pub fn listing_path(path: &Path) -> PathBuf {
    listing_path_for(path, cfg!(windows), 120)
}

fn listing_path_for(path: &Path, windows: bool, threshold: usize) -> PathBuf {
    let Some(text) = path.to_str() else { return path.to_path_buf() };
    if !windows || text.len() < threshold || text.starts_with(r"\\?\") {
        return path.to_path_buf();
    }
    let backslashes = text.replace('/', "\\");
    if let Some(unc) = backslashes.strip_prefix(r"\\") {
        PathBuf::from(format!(r"\\?\UNC\{unc}"))
    } else if is_drive_path(text) {
        PathBuf::from(format!(r"\\?\{backslashes}"))
    } else {
        path.to_path_buf()
    }
}

/// `C:\...` or `C:/...` (or just `C:`).
fn is_drive_path(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/') && !text[1..].starts_with("://")
}

/// For the root folder of an SMB share: the URI of its server (`smb://server/`), which lists the
/// server's shares. `None` for any other path.
pub fn smb_server_of_share_root(path: &Path) -> Option<String> {
    let (base, rest, is_smb) = gvfs_location(path)?;
    if !is_smb || !rest.is_empty() {
        return None;
    }
    let server = base.strip_prefix("smb://")?.split('/').next()?;
    Some(format!("smb://{server}/"))
}

/// The folder part of the address `text` that ends with the path segment at byte `index`: clicking
/// `docs` in `/home/me/docs/old` gives `/home/me/docs`; in `smb://srv/share/dir`, clicking `share`
/// gives `smb://srv/share` and clicking the scheme or server gives `smb://srv`. `None` if the
/// text is not an absolute path or URI.
pub fn path_prefix_at(text: &str, index: usize) -> Option<String> {
    let index = index.min(text.len());
    if is_drive_path(text) || (text.starts_with(r"\\") && !text.starts_with(r"\\?\")) {
        return Some(windows_prefix_at(text, index));
    }
    let start = match text.find("://") {
        Some(p) => p + 3,
        None if text.starts_with('/') => 0,
        None => return None,
    };
    let host_end = text[start..].find('/').map_or(text.len(), |i| start + i);
    if start > 0 && index <= host_end {
        return (host_end > start).then(|| text[..host_end].to_owned());
    }
    if start == 0 && index == 0 {
        return Some("/".to_owned());
    }
    let end = text[index..].find('/').map_or(text.len(), |i| index + i);
    Some(if end == 0 { "/".to_owned() } else { text[..end].to_owned() })
}

/// `path_prefix_at` for Windows addresses: `C:\Users\me\docs` (also with `/`) and
/// `\\server\share\dir`. The drive (or server and share) is the root folder.
fn windows_prefix_at(text: &str, index: usize) -> String {
    let sep = |c: char| c == '\\' || c == '/';
    let find_sep = |from: usize| text[from..].find(sep).map(|i| from + i);
    let root_end = if let Some(unc) = text.strip_prefix(r"\\") {
        // `\\server\share`: root ends at the separator after the share (or the text's end).
        let server_end = unc.find(sep).map(|i| i + 2);
        match server_end {
            Some(s) => find_sep(s + 1).unwrap_or(text.len()),
            None => text.len(),
        }
    } else {
        // `C:` plus its separator.
        let after = text[2..].chars().next().map_or(2, |c| 2 + c.len_utf8());
        after.min(text.len())
    };
    if index < root_end || (index == root_end && text.starts_with(r"\\")) {
        let root = &text[..root_end];
        return if is_drive_path(text) && root.len() == 2 { format!("{root}\\") } else { root.to_owned() };
    }
    let end = find_sep(index).unwrap_or(text.len());
    if end <= root_end {
        return text[..root_end].to_owned();
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_saved_fuse_path_names_the_share_to_mount() {
        use super::gvfs_mount_uri;
        let g = Path::new("/run/user/1000/gvfs");
        let got = |p: &str| gvfs_mount_uri(Path::new(p), g);
        let want = |uri: &str, rest: &str| Some((uri.to_owned(), std::path::PathBuf::from(rest)));
        assert_eq!(got("/run/user/1000/gvfs/smb-share:server=nas,share=docs/a b/c"), want("smb://nas/docs", "a b/c"));
        assert_eq!(got("/run/user/1000/gvfs/smb-share:server=nas,share=my share"), want("smb://nas/my%20share", ""));
        assert_eq!(got("/run/user/1000/gvfs/smb-share:server=nas,share=docs,user=me/x"), want("smb://me@nas/docs", "x"));
        assert_eq!(got("/run/user/1000/gvfs/sftp:host=box,user=me/srv"), want("sftp://me@box", "srv"));
        assert_eq!(got("/home/me/gvfs/smb-share:server=nas,share=docs"), None);
        assert_eq!(got("/run/user/1000/gvfs"), None);
    }

    #[test]
    fn smb_address_maps_to_the_fuse_folder() {
        use super::smb_uri_fuse_path;
        use std::path::Path;
        let g = Path::new("/run/user/1000/gvfs");
        assert_eq!(
            gvfs_uri_fuse_path("mtp://Phone_123/Internal%20shared%20storage/DCIM", g).unwrap(),
            Path::new("/run/user/1000/gvfs/mtp:host=Phone_123/Internal shared storage/DCIM")
        );
        assert_eq!(gvfs_uri_fuse_path("gphoto2://Cam/", g).unwrap(), Path::new("/run/user/1000/gvfs/gphoto2:host=Cam"));
        assert_eq!(gvfs_uri_fuse_path("smb://nas/archive", g), smb_uri_fuse_path("smb://nas/archive", g));
        assert_eq!(gvfs_uri_fuse_path("sftp://host/x", g), None);
        assert!(is_on_gvfs_mount(Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=lolle/a.txt"), g));
        assert!(is_on_gvfs_mount(Path::new("/run/user/1000/gvfs/mtp:host=Phone/DCIM"), g));
        assert!(!is_on_gvfs_mount(g, g));
        assert!(!is_on_gvfs_mount(Path::new("/home/user/a.txt"), g));
        assert!(!is_on_gvfs_mount(Path::new("/run/user/1000/gvfsx/a"), g));
        assert_eq!(smb_uri_fuse_path("smb://nas/archive", g).unwrap(), Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=archive"));
        assert_eq!(smb_uri_fuse_path("smb://nas/lolle/a%20b/c", g).unwrap(), Path::new("/run/user/1000/gvfs/smb-share:server=nas,share=lolle/a b/c"));
        assert!(smb_uri_fuse_path("smb://nas/", g).is_none());
        assert!(smb_uri_fuse_path("sftp://nas/x", g).is_none());
    }

    #[test]
    fn share_address_is_server_plus_name() {
        assert_eq!(super::smb_share_uri("smb://nas/", "photos"), "smb://nas/photos");
        assert_eq!(super::smb_share_uri("smb://nas", "my share"), "smb://nas/my%20share");
    }

    // GVfs mounts exist on Linux only, and a folder name with ':' is not valid on Windows.
    #[cfg(unix)]
    #[test]
    fn smb_address_finds_a_mount_folder_with_user_and_other_case() {
        let dir = std::env::temp_dir().join(format!("mpfm-gvfs-{}", std::process::id()));
        let mount = dir.join("smb-share:server=NAS,share=Lolle,user=me");
        std::fs::create_dir_all(&mount).unwrap();
        let found = super::smb_uri_fuse_path("smb://me@nas/lolle/sub", &dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, mount.join("sub"));
    }

    use super::*;
    use crate::testutil::scratch;

    #[test]
    fn windows_addresses_are_clickable_too() {
        let t = r"C:\Users\me\docs\old";
        assert_eq!(path_prefix_at(t, 0).as_deref(), Some(r"C:\"));
        assert_eq!(path_prefix_at(t, 1).as_deref(), Some(r"C:\"));
        assert_eq!(path_prefix_at(t, 2).as_deref(), Some(r"C:\"));
        assert_eq!(path_prefix_at(t, 5).as_deref(), Some(r"C:\Users"));
        assert_eq!(path_prefix_at(t, 9).as_deref(), Some(r"C:\Users\me"));
        assert_eq!(path_prefix_at(t, 14).as_deref(), Some(r"C:\Users\me\docs"));
        assert_eq!(path_prefix_at(t, 20).as_deref(), Some(r"C:\Users\me\docs\old"));
        assert_eq!(path_prefix_at("D:/data/x", 6).as_deref(), Some("D:/data"));
        assert_eq!(path_prefix_at("D:/data/x", 1).as_deref(), Some("D:/"));
        let unc = r"\\srv\share\dir\sub";
        assert_eq!(path_prefix_at(unc, 3).as_deref(), Some(r"\\srv\share"));
        assert_eq!(path_prefix_at(unc, 9).as_deref(), Some(r"\\srv\share"));
        assert_eq!(path_prefix_at(unc, 14).as_deref(), Some(r"\\srv\share\dir"));
        assert_eq!(path_prefix_at(unc, 19).as_deref(), Some(r"\\srv\share\dir\sub"));
        assert_eq!(path_prefix_at(r"\\srv", 3).as_deref(), Some(r"\\srv"));
        assert_eq!(path_prefix_at("relative\\path", 3), None);
        // A scheme is not a drive letter.
        assert_eq!(path_prefix_at("s://srv/x", 5).as_deref(), Some("s://srv"));
    }

    #[test]
    fn long_windows_paths_get_the_verbatim_prefix_for_listing() {
        let long = format!(r"C:\{}", "a\\".repeat(70));
        let p = listing_path_for(Path::new(&long), true, 120);
        assert_eq!(p, PathBuf::from(format!(r"\\?\{long}")));
        assert_eq!(display_address(&p), long);
        // Short paths, other systems and already prefixed paths stay as they are.
        assert_eq!(listing_path_for(Path::new(r"C:\short"), true, 120), PathBuf::from(r"C:\short"));
        assert_eq!(listing_path_for(Path::new(&long), false, 120), PathBuf::from(&long));
        assert_eq!(listing_path_for(&p, true, 120), p);
        let unc = format!(r"\\srv\share\{}", "b\\".repeat(70));
        assert_eq!(listing_path_for(Path::new(&unc), true, 120), PathBuf::from(format!(r"\\?\UNC\srv\share\{}", "b\\".repeat(70))));
        assert_eq!(strip_verbatim(r"\\?\UNC\srv\share\x"), r"\\srv\share\x");
        assert_eq!(strip_verbatim("/home/me"), "/home/me");
        // Forward slashes are not understood behind the prefix: they become backslashes.
        assert_eq!(listing_path_for(Path::new(&format!("C:/{}", "a/".repeat(70))), true, 120), PathBuf::from(format!(r"\\?\C:\{}", "a\\".repeat(70))));
    }

    #[test]
    fn address_resolution() {
        let (cwd, home) = (Path::new("/work/proj"), Some(Path::new("/home/me")));
        let r = |t: &str| resolve_address(t, cwd, home);
        assert_eq!(r("/etc/"), Some(PathBuf::from("/etc")));
        assert_eq!(r("  /usr//lib  "), Some(PathBuf::from("/usr/lib")));
        assert_eq!(r("~"), Some(PathBuf::from("/home/me")));
        assert_eq!(r("~/docs"), Some(PathBuf::from("/home/me/docs")));
        assert_eq!(r("sub/dir"), Some(PathBuf::from("/work/proj/sub/dir")));
        assert_eq!(r(".."), Some(PathBuf::from("/work")));
        assert_eq!(r("./a/../b"), Some(PathBuf::from("/work/proj/b")));
        assert_eq!(r("/a/b/../../.."), Some(PathBuf::from("/")));
        assert_eq!(r("/"), Some(PathBuf::from("/")));
        assert_eq!(r(""), None);
        assert_eq!(r("   "), None);
        // Without a home folder `~` cannot be resolved.
        assert_eq!(resolve_address("~", cwd, None), None);
    }

    fn tree(tag: &str) -> PathBuf {
        let root = scratch(tag);
        for dir in ["alpha", "alpine", "Beta", "zeta1", "zeta2", ".hidden", "only"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        fs::write(root.join("alfile.txt"), "x").unwrap();
        fs::create_dir(root.join("alpha/inner")).unwrap();
        root
    }

    fn complete(root: &Path, text: &str) -> Option<Completion> {
        complete_folders(text, root, Some(root), false)
    }

    #[test]
    fn windows_separators_are_recognised_only_on_windows() {
        assert!(is_separator('/', false) && is_separator('/', true));
        assert!(!is_separator('\\', false) && is_separator('\\', true));
        // `~\docs` expands on Windows; on Unix it is just a strange file name.
        let (cwd, home) = (Path::new("/work"), Some(Path::new("/home/me")));
        assert_eq!(resolve_address_for("~\\docs", cwd, home, true), Some(PathBuf::from("/home/me/docs")));
        assert_eq!(resolve_address_for("~\\docs", cwd, home, false), Some(PathBuf::from("/work/~\\docs")));
    }

    #[test]
    fn single_match_and_common_prefix() {
        let root = tree("complete-basic");
        let c = complete(&root, "on").unwrap();
        assert_eq!((c.base.as_str(), c.candidates.as_slice(), c.common.as_str()), ("", &["only".to_owned()][..], "only"));

        let c = complete(&root, "al").unwrap();
        assert_eq!(c.candidates, ["alpha", "alpine"]); // the file "alfile.txt" is not offered
        assert_eq!(c.common, "alp");

        let c = complete(&root, "ze").unwrap();
        assert_eq!(c.candidates, ["zeta1", "zeta2"]);
        assert_eq!(c.common, "zeta");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn base_is_kept_as_typed_and_nested_dirs_work() {
        let root = tree("complete-base");
        let c = complete(&root, "alpha/in").unwrap();
        assert_eq!((c.base.as_str(), c.candidates.as_slice()), ("alpha/", &["inner".to_owned()][..]));
        let c = complete(&root, "~/alph").unwrap();
        assert_eq!(c.base, "~/");
        let abs = format!("{}/zeta", root.display());
        let c = complete(&root, &abs).unwrap();
        assert_eq!(c.base, format!("{}/", root.display()));
        assert_eq!(c.candidates.len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_text_lists_the_current_folders_without_hidden_ones() {
        let root = tree("complete-empty");
        let c = complete(&root, "").unwrap();
        assert_eq!(c.candidates, ["alpha", "alpine", "Beta", "only", "zeta1", "zeta2"]);
        assert_eq!(c.common, "");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hidden_folders_need_a_dot_or_the_setting() {
        let root = tree("complete-hidden");
        assert!(complete(&root, "hid").is_none());
        assert_eq!(complete(&root, ".hi").unwrap().candidates, [".hidden"]);
        assert_eq!(complete_folders("hid", &root, Some(&root), true), None); // prefix is "hid", not ".hid"
        let c = complete_folders("", &root, Some(&root), true).unwrap();
        assert!(c.candidates.contains(&".hidden".to_owned()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn case_is_only_ignored_when_nothing_matches_exactly() {
        let root = tree("complete-case");
        assert_eq!(complete(&root, "be").unwrap().candidates, ["Beta"]);
        // Typed case is kept when it does not match the folder's case.
        assert_eq!(complete(&root, "be").unwrap().common, "Beta");
        // Exact-case matches win over case-insensitive ones.
        fs::create_dir(root.join("beta-lower")).unwrap();
        assert_eq!(complete(&root, "be").unwrap().candidates, ["beta-lower"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn nothing_to_complete() {
        let root = tree("complete-none");
        assert!(complete(&root, "qqq").is_none());
        assert!(complete(&root, "nosuchdir/x").is_none());
        assert!(complete(&root, "sftp://host/pa").is_none());
        assert!(complete(&root, "alfile").is_none()); // only a file matches
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_to_folders_count_as_folders() {
        let root = tree("complete-link");
        std::os::unix::fs::symlink(root.join("only"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(root.join("alfile.txt"), root.join("flink")).unwrap();
        assert_eq!(complete(&root, "li").unwrap().candidates, ["link"]);
        assert!(complete(&root, "fl").is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn common_prefix_is_by_character() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(common_prefix(&names(&["äpfel", "äpfelmus"])), "äpfel");
        assert_eq!(common_prefix(&names(&["a", "b"])), "");
        assert_eq!(common_prefix(&[]), "");
    }

    #[test]
    fn gvfs_mounts_are_shown_as_uris() {
        let p = Path::new("/run/user/1000/gvfs/smb-share:server=server.example,share=docs/docs/a b");
        assert_eq!(display_address(p), "smb://server.example/docs/docs/a b");
        let root = Path::new("/run/user/1000/gvfs/smb-share:server=server.example,share=docs");
        assert_eq!(display_address(root), "smb://server.example/docs");
        assert_eq!(smb_server_of_share_root(root).as_deref(), Some("smb://server.example/"));
        assert_eq!(smb_server_of_share_root(&root.join("docs")), None);
        assert_eq!(display_address(Path::new("/run/user/1000/gvfs/sftp:host=h.example,user=bob,port=2222/x")), "sftp://bob@h.example:2222/x");
        assert_eq!(display_address(Path::new("/run/user/1000/gvfs/smb-share:server=a%20b,share=c")), "smb://a b/c");
        let phone = Path::new("/run/user/1000/gvfs/mtp:host=Xiaomi_Redmi_Note_8_Pro_abc/Internal shared storage/DCIM");
        assert_eq!(display_address(phone), "mtp://Xiaomi_Redmi_Note_8_Pro_abc/Internal shared storage/DCIM");
        assert_eq!(display_address(Path::new("/run/user/1000/gvfs/gphoto2:host=Canon_EOS")), "gphoto2://Canon_EOS");
        assert_eq!(display_address(Path::new("/home/me/gvfs/docs")), "/home/me/gvfs/docs");
        assert_eq!(display_address(Path::new("/tmp/x")), "/tmp/x");
    }

    #[test]
    fn clicking_a_path_segment_gives_the_folder_up_to_it() {
        let t = "/home/me/docs/old";
        assert_eq!(path_prefix_at(t, 0).as_deref(), Some("/"));
        assert_eq!(path_prefix_at(t, 2).as_deref(), Some("/home"));
        assert_eq!(path_prefix_at(t, 6).as_deref(), Some("/home/me"));
        assert_eq!(path_prefix_at(t, 10).as_deref(), Some("/home/me/docs"));
        assert_eq!(path_prefix_at(t, 14).as_deref(), Some("/home/me/docs/old"));
        let u = "smb://srv/share/dir";
        assert_eq!(path_prefix_at(u, 1).as_deref(), Some("smb://srv"));
        assert_eq!(path_prefix_at(u, 7).as_deref(), Some("smb://srv"));
        assert_eq!(path_prefix_at(u, 11).as_deref(), Some("smb://srv/share"));
        assert_eq!(path_prefix_at(u, 17).as_deref(), Some("smb://srv/share/dir"));
        assert_eq!(path_prefix_at("relative/path", 3), None);
    }
}
