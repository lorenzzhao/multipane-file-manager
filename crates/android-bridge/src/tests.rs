use super::*;
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mpfm-bridge-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn call(e: &mut Engine, cmd: &str, args: &[&str]) -> String {
    let a: Vec<String> = args.iter().map(|x| x.to_string()).collect();
    e.call(cmd, &a)
}

/// Waits until the task `id` ends and returns its state text.
fn finish(e: &mut Engine, id: &str) -> String {
    let start = Instant::now();
    loop {
        let line = call(e, "poll", &[]).lines().find(|l| l.split('\t').next() == Some(id)).unwrap().to_owned();
        let state = line.split('\t').nth(1).unwrap().to_owned();
        if state != "waiting" && state != "running" {
            return state;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "task did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn listing_sorts_hides_and_encodes() {
    let d = temp("list");
    std::fs::create_dir(d.join("zeta")).unwrap();
    std::fs::write(d.join("b.txt"), "12345").unwrap();
    std::fs::write(d.join("A.txt"), "1").unwrap();
    std::fs::write(d.join(".hid"), "").unwrap();
    let mut e = Engine::default();
    let names = |t: String| t.lines().map(|l| l.split('\t').next().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(call(&mut e, "list", &[&s(&d), "0", "0", "0"])), ["zeta", "A.txt", "b.txt"]);
    assert_eq!(names(call(&mut e, "list", &[&s(&d), "1", "1", "1"])), ["zeta", "b.txt", "A.txt", ".hid"]);
    assert!(call(&mut e, "list", &["/nonexistent-mpfm", "0", "0", "0"]).starts_with('!'));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn mkdir_and_rename_validate_names() {
    let d = temp("names");
    let mut e = Engine::default();
    assert_eq!(call(&mut e, "mkdir", &[&s(&d), "new"]), "");
    assert!(d.join("new").is_dir());
    assert!(call(&mut e, "mkdir", &[&s(&d), "new"]).starts_with('!'));
    assert!(call(&mut e, "mkdir", &[&s(&d), "a/b"]).starts_with('!'));
    assert!(call(&mut e, "mkdir", &[&s(&d), ".."]).starts_with('!'));
    assert_eq!(call(&mut e, "rename", &[&s(&d.join("new")), "renamed"]), "");
    assert!(d.join("renamed").is_dir());
    assert!(call(&mut e, "rename", &[&s(&d.join("renamed")), ""]).starts_with('!'));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn copy_with_each_conflict_policy_and_verify() {
    let d = temp("copy");
    std::fs::write(d.join("f.txt"), "new").unwrap();
    std::fs::create_dir(d.join("out")).unwrap();
    std::fs::write(d.join("out/f.txt"), "old").unwrap();
    let mut e = Engine::default();
    let (src, out) = (s(&d.join("f.txt")), s(&d.join("out")));
    assert_eq!(call(&mut e, "conflicts", &[&out, &src]), "f.txt");
    let id = call(&mut e, "op", &["0", "0", "0", &out, &src]); // skip
    assert_eq!(finish(&mut e, &id), "done");
    assert_eq!(std::fs::read_to_string(d.join("out/f.txt")).unwrap(), "old");
    let id = call(&mut e, "op", &["0", "2", "1", &out, &src]); // keep both, verified
    assert_eq!(finish(&mut e, &id), "done");
    assert_eq!(std::fs::read_to_string(d.join("out/f (1).txt")).unwrap(), "new");
    let id = call(&mut e, "op", &["0", "1", "0", &out, &src]); // overwrite
    assert_eq!(finish(&mut e, &id), "done");
    assert_eq!(std::fs::read_to_string(d.join("out/f.txt")).unwrap(), "new");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn move_and_delete_and_the_into_itself_refusal() {
    let d = temp("move");
    std::fs::create_dir_all(d.join("a/inner")).unwrap();
    std::fs::write(d.join("a/x.txt"), "x").unwrap();
    std::fs::create_dir(d.join("b")).unwrap();
    let mut e = Engine::default();
    let id = call(&mut e, "op", &["1", "2", "0", &s(&d.join("b")), &s(&d.join("a/x.txt"))]);
    assert_eq!(finish(&mut e, &id), "done");
    assert!(d.join("b/x.txt").exists() && !d.join("a/x.txt").exists());
    let id = call(&mut e, "op", &["0", "2", "0", &s(&d.join("a/inner")), &s(&d.join("a"))]);
    assert_eq!(finish(&mut e, &id), "failed");
    assert!(call(&mut e, "result", &[&id]).starts_with('!'));
    let id = call(&mut e, "op", &["2", "0", "0", "", &s(&d.join("b/x.txt"))]);
    assert_eq!(finish(&mut e, &id), "done");
    assert!(!d.join("b/x.txt").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn find_checksums_compare_sync() {
    let d = temp("tools");
    std::fs::create_dir_all(d.join("l/sub")).unwrap();
    std::fs::create_dir(d.join("r")).unwrap();
    std::fs::write(d.join("l/sub/note.txt"), "needle here").unwrap();
    std::fs::write(d.join("l/other.bin"), "abc").unwrap();
    let mut e = Engine::default();
    // searching runs on its own thread; poll until it is done
    let search = |e: &mut Engine, args: &[&str]| -> Vec<String> {
        let id = call(e, "search_start", args);
        assert!(!id.starts_with('!'), "{id}");
        for _ in 0..200 {
            let r = call(e, "search_poll", &[&id, "0"]);
            let mut lines = r.lines();
            if lines.next() != Some("running") {
                call(e, "search_drop", &[&id]);
                return lines.map(str::to_owned).collect();
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("search did not finish");
    };
    let l = s(&d.join("l"));
    // root text scope regex word case min max hidden
    let hits = search(&mut e, &[&l, "*.txt", "0", "0", "0", "0", "", "", "0"]);
    assert_eq!(hits.len(), 1);
    assert!(hits[0].ends_with("note.txt"));
    let hits = search(&mut e, &[&l, "NEEDLE", "1", "0", "0", "0", "", "", "0"]);
    assert!(hits[0].ends_with("note.txt"));
    let hits = search(&mut e, &[&l, r"ne+dle\s", "1", "1", "0", "1", "", "", "0"]);
    assert!(hits[0].ends_with("note.txt"));
    assert!(search(&mut e, &[&l, "needl", "1", "0", "1", "0", "", "", "0"]).is_empty(), "whole word");
    assert_eq!(call(&mut e, "search_check", &["(", "0", "1", "0", "0"]).starts_with('!'), true);
    assert_eq!(call(&mut e, "search_check", &["(", "0", "0", "0", "0"]), "", "plain text is always valid");
    assert!(call(&mut e, "search_start", &[&l, "(", "0", "1", "0", "0", "", "", "0"]).starts_with('!'));
    let id = call(&mut e, "sums", &[&s(&d.join("l/other.bin"))]);
    finish(&mut e, &id);
    assert!(call(&mut e, "result", &[&id]).starts_with("ba7816bf"), "sha256 of abc");
    let id = call(&mut e, "sums_write", &[&s(&d.join("l")), &s(&d.join("l/other.bin"))]);
    assert_eq!(finish(&mut e, &id), "done");
    let id = call(&mut e, "verify", &[&s(&d.join("l/SHA256SUMS"))]);
    finish(&mut e, &id);
    assert!(call(&mut e, "result", &[&id]).starts_with("ok\t"));
    let id = call(&mut e, "compare", &[&s(&d.join("l")), &s(&d.join("r")), "0"]);
    finish(&mut e, &id);
    assert!(call(&mut e, "result", &[&id]).contains("only-left"));
    let id = call(&mut e, "sync", &[&s(&d.join("l")), &s(&d.join("r")), "0"]);
    assert_eq!(finish(&mut e, &id), "done");
    assert!(d.join("r/sub/note.txt").exists());
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn zip_extract_and_browse() {
    let d = temp("zip");
    std::fs::create_dir(d.join("src")).unwrap();
    std::fs::write(d.join("src/a.txt"), "aaa").unwrap();
    let mut e = Engine::default();
    let z = s(&d.join("out.zip"));
    let id = call(&mut e, "zip", &[&z, &s(&d.join("src/a.txt"))]);
    assert_eq!(finish(&mut e, &id), "done");
    assert_eq!(call(&mut e, "is_archive", &[&z]), "true");
    let id = call(&mut e, "extract", &[&z, &s(&d.join("ex"))]);
    assert_eq!(finish(&mut e, &id), "done");
    assert_eq!(std::fs::read_to_string(d.join("ex/a.txt")).unwrap(), "aaa");
    let id = call(&mut e, "archive_open", &[&z, &s(&d.join("cache"))]);
    assert_eq!(finish(&mut e, &id), "done");
    let dir = call(&mut e, "result", &[&id]);
    assert!(Path::new(&dir).join("a.txt").exists(), "{dir}");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn viewer() {
    let d = temp("view");
    std::fs::write(d.join("t.txt"), "hello").unwrap();
    std::fs::write(d.join("b.bin"), [0u8, 1, 2]).unwrap();
    let mut e = Engine::default();
    assert!(call(&mut e, "preview", &[&s(&d.join("t.txt")), "100"]).starts_with("T0\nhello"));
    assert!(call(&mut e, "preview", &[&s(&d.join("b.bin")), "100"]).starts_with('H'));
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn history_closed_tabs_and_tab_rules() {
    let mut e = Engine::default();
    call(&mut e, "hist_new", &["1", "/a"]);
    call(&mut e, "hist_record", &["1", "/b"]);
    assert_eq!(call(&mut e, "hist_state", &["1"]), "10");
    assert_eq!(call(&mut e, "hist_step", &["1", "-1"]), "/a");
    assert_eq!(call(&mut e, "hist_state", &["1"]), "01");
    assert_eq!(call(&mut e, "hist_step", &["1", "1"]), "/b");
    assert_eq!(call(&mut e, "hist_step", &["1", "1"]), "");
    call(&mut e, "closed_push", &["0", "/x", "2", "size"]);
    assert_eq!(call(&mut e, "closed_pop", &["0"]), "/x\t2\tsize");
    assert_eq!(call(&mut e, "closed_pop", &["0"]), "");
    assert_eq!(call(&mut e, "can_close_tab", &["1", "0"]), "false");
    assert_eq!(call(&mut e, "can_close_tab", &["2", "1"]), "true");
    assert_eq!(call(&mut e, "can_move_tab", &["2", "0", "1"]), "true");
    assert_eq!(call(&mut e, "can_move_tab", &["1", "0", "1"]), "false");
    assert_eq!(call(&mut e, "can_move_tab", &["2", "0", "16"]), "false");
    assert_eq!(call(&mut e, "cycle", &["0", "-1", "3"]), "2");
    assert_eq!(call(&mut e, "focus_share", &["1"]), "0.68");
}

#[test]
fn status_text_and_delete_prompt() {
    let mut e = Engine::default();
    assert_eq!(call(&mut e, "status", &["42", "0", "0", "-1"]), "42 items");
    assert!(call(&mut e, "status", &["42", "3", "2000", "5000"]).contains("3 of 42 selected"));
    assert!(call(&mut e, "delete_prompt", &["", "/x/y.txt"]).starts_with("Permanently delete 1 item"));
}

#[test]
fn settings_bookmarks_and_sessions_live_in_the_injected_folders() {
    let base = temp("cfg");
    assert!(core_config::set_base_dirs(core_config::BaseDirs { home: base.clone(), config: base.join("config"), cache: base.join("cache") }));
    let mut e = Engine::default();
    assert!(call(&mut e, "cfg_get", &[]).contains("verify_after_copy\t0"));
    assert_eq!(call(&mut e, "cfg_set", &["verify_after_copy", "1"]), "");
    assert!(call(&mut e, "cfg_get", &[]).contains("verify_after_copy\t1"));
    assert!(base.join("config/multipane-file-manager/settings.toml").exists());

    assert_eq!(call(&mut e, "bm", &["add", "/sdcard/DCIM"]), "");
    assert_eq!(call(&mut e, "bm", &["add_pair", "work", "/a", "/b"]), "");
    assert_eq!(call(&mut e, "bm", &["recent", "/sdcard"]), "");
    let list = call(&mut e, "bm_list", &[]);
    assert!(list.contains("f\t/sdcard/DCIM") && list.contains("p\twork\t/a\t/b") && list.contains("r\t/sdcard"), "{list}");
    assert_eq!(call(&mut e, "bm", &["remove", "/sdcard/DCIM"]), "");
    assert!(!call(&mut e, "bm_list", &[]).contains("f\t/sdcard/DCIM"));

    let home = s(&base);
    let tabs = format!("{home}\n{home}");
    assert_eq!(call(&mut e, "session_save", &["1", &tabs, "name\nsize:desc", "0", &home, "name"]), "");
    let loaded = call(&mut e, "session_load", &[&home]);
    assert!(loaded.contains(&format!("L0\t1\t{home}\tsize:desc")) && loaded.contains(&format!("R0\t0\t{home}\tname")), "{loaded}");
    assert_eq!(call(&mut e, "sessions", &["put", "daily", "0", &home, "name", "0", &home, "name"]), "");
    assert_eq!(call(&mut e, "sessions_list", &[]), "daily");
    assert_eq!(call(&mut e, "sessions", &["rename", "daily", "weekly"]), "");
    assert!(call(&mut e, "sessions", &["get", "weekly", &home]).contains("L0\t0"));
    assert_eq!(call(&mut e, "sessions", &["remove", "weekly"]), "");
    assert_eq!(call(&mut e, "sessions_list", &[]), "");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn network_tabs_survive_a_restore() {
    assert!(crate::is_restorable("/smb/nas.invalid/share/dir"));
    assert!(!crate::is_restorable("/no/such/folder"));
}
