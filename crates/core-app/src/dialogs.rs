//! Decisions and wording behind the dialogs: what a front end asks, refuses or names, without any
//! widget code (so the wording and the rules are the same in every front end).

use core_tools::compare::DiffKind;
use std::path::{Path, PathBuf};

/// Title and detail text of the "delete permanently" question. `why` is an extra sentence in
/// front of "This cannot be undone." (for example that a place has no trash).
pub fn delete_prompt(sources: &[PathBuf], why: Option<&str>) -> (String, String) {
    let mut names: Vec<String> = sources.iter().take(8).map(|p| file_name_of(p)).collect();
    if sources.len() > 8 {
        names.push(format!("... and {} more", sources.len() - 8));
    }
    let why = why.map(|w| format!("{w} ")).unwrap_or_default();
    (format!("Permanently delete {} item(s)?", sources.len()), format!("{}\n\n{why}This cannot be undone.", names.join("\n")))
}

/// Names of the `sources` that already exist in `dest` (what a copy or move would overwrite).
pub fn find_conflicts(sources: &[PathBuf], dest: &Path) -> Vec<String> {
    sources
        .iter()
        .filter_map(|s| s.file_name())
        .filter(|name| dest.join(name).symlink_metadata().is_ok())
        .map(|name| name.to_string_lossy().into_owned())
        .collect()
}

/// Renames `path` to `new_name` (a file name in the same folder).
///
/// `shown` is the name the dialog was opened with. A name that is not valid
/// UTF-8 is shown with replacement characters, so confirming it untouched
/// must do nothing rather than rename the file to the mangled text.
pub fn rename_to(path: &std::path::Path, shown: &str, new_name: &str) -> Result<(), String> {
    if new_name == shown {
        return Ok(());
    }
    if !valid_name(new_name) {
        return Err("That is not a valid name.".into());
    }
    let target = path.with_file_name(new_name);
    if target == path {
        return Ok(());
    }
    if target.symlink_metadata().is_ok() {
        return Err(format!("{new_name} already exists."));
    }
    std::fs::rename(path, &target).map_err(|e| e.to_string())
}

pub fn valid_name(name: &str) -> bool {
    core_tools::rename::is_valid_file_name(name)
}

/// True for addresses that need mounting through GVfs first: servers (sftp://, smb://, ftp://)
/// and devices on USB (mtp:// for phones, gphoto2:// for cameras).
pub fn is_server_address(address: &str) -> bool {
    ["sftp://", "smb://", "ftp://", "mtp://", "gphoto2://"].iter().any(|scheme| address.starts_with(scheme))
}

/// The address as a URI GIO accepts: spaces (as the address bar shows them, e.g. in
/// "mtp://phone/Internal shared storage") become %20.
pub fn as_uri(address: &str) -> String {
    address.replace(' ', "%20")
}

/// True for `smb://host` and `smb://host/`: a server without a share. Such an address cannot be
/// mounted (and has no local path); it can only be browsed for the list of shares.
pub fn is_smb_server_root(address: &str) -> bool {
    address.trim().strip_prefix("smb://").is_some_and(|rest| {
        let rest = rest.trim_end_matches('/');
        !rest.is_empty() && !rest.contains('/')
    })
}

/// The last component of a path as text (empty for none).
pub fn file_name_of(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// How a difference of the folder comparison is named in a list.
pub fn kind_text(kind: DiffKind) -> &'static str {
    match kind {
        DiffKind::OnlyLeft => "only left",
        DiffKind::OnlyRight => "only right",
        DiffKind::LeftNewer => "left newer",
        DiffKind::RightNewer => "right newer",
        DiffKind::Different => "differs",
    }
}

/// The name of an archive without its extension (for the folder it is extracted into).
pub fn archive_stem(name: &str) -> String {
    let lower = name.to_lowercase();
    for suffix in [".tar.gz", ".tgz", ".tar", ".zip", ".jar", ".7z"] {
        if lower.ends_with(suffix) {
            return name[..name.len() - suffix.len()].to_owned();
        }
    }
    name.to_owned()
}

/// First of `name`, `name (1)`, `name (2)`, ... that does not exist in `dir`.
pub fn unique_dir_name(dir: &Path, name: &str) -> PathBuf {
    (0u32..)
        .map(|n| if n == 0 { dir.join(name) } else { dir.join(format!("{name} ({n})")) })
        .find(|p| std::fs::symlink_metadata(p).is_err())
        .expect("u32 range exhausted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_stems() {
        assert_eq!(archive_stem("photos.tar.gz"), "photos");
        assert_eq!(archive_stem("Photos.TGZ"), "Photos");
        assert_eq!(archive_stem("a.b.zip"), "a.b");
        assert_eq!(archive_stem("Backup.7Z"), "Backup");
        assert_eq!(archive_stem("plain"), "plain");
    }

    #[test]
    fn unique_dir_names_skip_existing() {
        let dir = std::env::temp_dir().join(format!("mpfm-ui-uniq-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("x")).unwrap();
        std::fs::create_dir_all(dir.join("x (1)")).unwrap();
        assert_eq!(unique_dir_name(&dir, "x"), dir.join("x (2)"));
        assert_eq!(unique_dir_name(&dir, "y"), dir.join("y"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn phones_and_cameras_are_mounted_like_servers() {
        assert!(is_server_address("mtp://Xiaomi_Redmi_Note_8_Pro_abc/"));
        assert!(is_server_address("gphoto2://Canon_EOS/"));
        assert!(!is_server_address("/home/user"));
        assert_eq!(as_uri("mtp://phone/Internal shared storage/DCIM"), "mtp://phone/Internal%20shared%20storage/DCIM");
    }

    #[test]
    fn smb_server_without_share_is_recognised() {
        assert!(is_smb_server_root("smb://server.example"));
        assert!(is_smb_server_root("smb://server.example/"));
        assert!(!is_smb_server_root("smb://server.example/share"));
        assert!(!is_smb_server_root("smb://"));
        assert!(!is_smb_server_root("sftp://host"));
    }

    #[cfg(unix)]
    #[test]
    fn renaming_handles_unchanged_invalid_and_non_utf8_names() {
        use std::os::unix::ffi::OsStringExt;
        let dir = std::env::temp_dir().join(format!("mpfm-rename-fn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // A file whose name is not valid UTF-8: the dialog shows it lossily.
        let raw = dir.join(std::ffi::OsString::from_vec(b"bad-\xff-name".to_vec()));
        std::fs::write(&raw, "x").unwrap();
        let shown = raw.file_name().unwrap().to_string_lossy().into_owned();
        assert!(shown.contains('\u{fffd}'));
        // Pressing OK without editing must leave the file alone.
        assert_eq!(rename_to(&raw, &shown, &shown), Ok(()));
        assert!(raw.exists(), "an untouched name must not rename the file");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        // Real renames, and the refusals.
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        std::fs::write(dir.join("taken.txt"), "t").unwrap();
        assert_eq!(rename_to(&dir.join("a.txt"), "a.txt", "b.txt"), Ok(()));
        assert!(dir.join("b.txt").exists() && !dir.join("a.txt").exists());
        assert!(rename_to(&dir.join("b.txt"), "b.txt", "taken.txt").is_err());
        for bad in ["", ".", "..", "x/y", "x\0y"] {
            assert!(rename_to(&dir.join("b.txt"), "b.txt", bad).is_err(), "{bad:?}");
        }
        assert_eq!(std::fs::read_to_string(dir.join("taken.txt")).unwrap(), "t");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_delete_question_lists_eight_names_and_counts_the_rest() {
        let sources: Vec<PathBuf> = (0..10).map(|i| PathBuf::from(format!("/d/f{i}"))).collect();
        let (title, detail) = delete_prompt(&sources, Some("Network locations have no trash."));
        assert_eq!(title, "Permanently delete 10 item(s)?");
        assert!(detail.starts_with("f0\nf1\n"), "{detail}");
        assert!(detail.contains("f7\n... and 2 more\n\nNetwork locations have no trash. This cannot be undone."), "{detail}");
        assert!(!detail.contains("f8"));
        let (_, plain) = delete_prompt(&sources[..1], None);
        assert_eq!(plain, "f0\n\nThis cannot be undone.");
    }

    #[test]
    fn conflicts_are_the_names_that_exist_in_the_destination() {
        let dir = std::env::temp_dir().join(format!("mpfm-conflicts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dest")).unwrap();
        std::fs::write(dir.join("dest/a.txt"), "x").unwrap();
        let sources = [PathBuf::from("/s/a.txt"), PathBuf::from("/s/b.txt")];
        assert_eq!(find_conflicts(&sources, &dir.join("dest")), vec!["a.txt".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn differences_are_named() {
        assert_eq!(kind_text(DiffKind::OnlyLeft), "only left");
        assert_eq!(kind_text(DiffKind::Different), "differs");
    }
}
