//! Multi-rename: build new names from a template, then apply them safely.
//!
//! Template tokens: `[N]` name without extension, `[E]` extension (without
//! the dot), `[C]` counter, `[C:3]` zero-padded counter. When a file has no
//! extension, a literal `.[E]` in the template disappears with it.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaseMode {
    #[default]
    Keep,
    Lower,
    Upper,
}

#[derive(Debug, Clone)]
pub struct RenameSpec {
    pub template: String,
    /// Plain-text find/replace applied after the template. Empty `find` = off.
    pub find: String,
    pub replace: String,
    pub start: u64,
    pub step: u64,
    pub case: CaseMode,
}

impl Default for RenameSpec {
    fn default() -> Self {
        RenameSpec {
            template: "[N].[E]".into(),
            find: String::new(),
            replace: String::new(),
            start: 1,
            step: 1,
            case: CaseMode::Keep,
        }
    }
}

pub fn is_valid_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Splits `name` into (stem, extension); dot files have no extension.
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i + 1..]),
        _ => (name, ""),
    }
}

/// Zero padding is capped: a typo like `[C:99999999999]` must not allocate gigabytes.
const MAX_PADDING: usize = 64;

fn expand(template: &str, stem: &str, ext: &str, counter: u64) -> String {
    let template = if ext.is_empty() { template.replace(".[E]", "") } else { template.to_owned() };
    let mut out = String::new();
    let mut rest = template.as_str();
    while let Some(open) = rest.find('[') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let token = &after[..close];
        match token {
            "N" => out.push_str(stem),
            "E" => out.push_str(ext),
            "C" => out.push_str(&counter.to_string()),
            _ => match token.strip_prefix("C:").and_then(|w| w.parse::<usize>().ok()) {
                Some(width) => out.push_str(&format!("{counter:0width$}", width = width.min(MAX_PADDING))),
                None => {
                    out.push('[');
                    out.push_str(token);
                    out.push(']');
                }
            },
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// New names for `names`, in the same order.
pub fn preview(names: &[String], spec: &RenameSpec) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let (stem, ext) = split_name(name);
            // Wrapping: huge start/step values must not panic (debug builds trap on overflow).
            let counter = spec.start.wrapping_add(spec.step.wrapping_mul(i as u64));
            let mut new = expand(&spec.template, stem, ext, counter);
            if !spec.find.is_empty() {
                new = new.replace(&spec.find, &spec.replace);
            }
            match spec.case {
                CaseMode::Keep => new,
                CaseMode::Lower => new.to_lowercase(),
                CaseMode::Upper => new.to_uppercase(),
            }
        })
        .collect()
}

/// Checks the names and returns the `(from, to)` pairs that actually change.
/// Fails on invalid names, duplicate targets and targets that already exist
/// outside the renamed set.
pub fn plan_renames(dir: &Path, old: &[String], new: &[String]) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    if old.len() != new.len() {
        return Err("name lists differ in length".into());
    }
    let mut seen = HashSet::new();
    for name in new {
        if !is_valid_file_name(name) {
            return Err(format!("invalid name: {name:?}"));
        }
        if !seen.insert(name.as_str()) {
            return Err(format!("duplicate target name: {name}"));
        }
    }
    let renamed: HashSet<&str> = old.iter().map(String::as_str).collect();
    let mut plan = Vec::new();
    for (from, to) in old.iter().zip(new) {
        if from == to {
            continue;
        }
        let target = dir.join(to);
        if fs::symlink_metadata(&target).is_ok() && !renamed.contains(to.as_str()) {
            return Err(format!("{to} already exists"));
        }
        plan.push((dir.join(from), target));
    }
    Ok(plan)
}

/// Applies a plan in two phases (via temporary names) so that swaps and
/// chains work. On failure everything already renamed is rolled back.
pub fn apply_renames(plan: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let pid = std::process::id();
    let temp_of = |i: usize, from: &Path| from.with_file_name(format!(".mpfm-rename-{pid}-{i}"));

    let mut moved_to_temp = Vec::new();
    for (i, (from, _)) in plan.iter().enumerate() {
        let temp = temp_of(i, from);
        if let Err(e) = fs::rename(from, &temp) {
            rollback(plan, &moved_to_temp, 0, &temp_of);
            return Err(format!("{}: {e}", from.display()));
        }
        moved_to_temp.push(i);
    }
    let mut finished = 0;
    for (i, (from, to)) in plan.iter().enumerate() {
        if let Err(e) = fs::rename(temp_of(i, from), to) {
            rollback(plan, &moved_to_temp, finished, &temp_of);
            return Err(format!("{}: {e}", to.display()));
        }
        finished += 1;
    }
    Ok(())
}

/// Undo: finished items go back from target to source, the rest from temp.
fn rollback(
    plan: &[(PathBuf, PathBuf)],
    moved_to_temp: &[usize],
    finished: usize,
    temp_of: &dyn Fn(usize, &Path) -> PathBuf,
) {
    for &i in moved_to_temp {
        let (from, to) = &plan[i];
        if i < finished {
            let _ = fs::rename(to, temp_of(i, from));
        }
    }
    for &i in moved_to_temp {
        let (from, _) = &plan[i];
        let _ = fs::rename(temp_of(i, from), from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::scratch;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn counter_template_with_padding() {
        let spec = RenameSpec { template: "photo_[C:3].[E]".into(), start: 7, ..RenameSpec::default() };
        assert_eq!(preview(&names(&["a.jpg", "b.JPG"]), &spec), ["photo_007.jpg", "photo_008.JPG"]);
    }

    #[test]
    fn extension_less_and_dotfiles() {
        let spec = RenameSpec { template: "x_[N].[E]".into(), ..RenameSpec::default() };
        assert_eq!(preview(&names(&["README", ".bashrc", "a.tar.gz"]), &spec), ["x_README", "x_.bashrc", "x_a.tar.gz"]);
    }

    #[test]
    fn find_replace_and_case() {
        let spec = RenameSpec {
            find: " ".into(),
            replace: "_".into(),
            case: CaseMode::Lower,
            ..RenameSpec::default()
        };
        assert_eq!(preview(&names(&["My File.TXT"]), &spec), ["my_file.txt"]);
    }

    #[test]
    fn unknown_tokens_stay_literal() {
        let spec = RenameSpec { template: "[X][N]".into(), ..RenameSpec::default() };
        assert_eq!(preview(&names(&["a.txt"]), &spec), ["[X]a"]);
    }

    #[test]
    fn plan_rejects_bad_input() {
        let root = scratch("rename-plan");
        fs::write(root.join("a"), "").unwrap();
        fs::write(root.join("b"), "").unwrap();
        fs::write(root.join("exists"), "").unwrap();
        assert!(plan_renames(&root, &names(&["a", "b"]), &names(&["x", "x"])).is_err());
        assert!(plan_renames(&root, &names(&["a"]), &names(&["exists"])).is_err());
        assert!(plan_renames(&root, &names(&["a"]), &names(&["../evil"])).is_err());
        assert!(plan_renames(&root, &names(&["a"]), &names(&[""])).is_err());
        // Unchanged names are dropped, a swap inside the set is allowed.
        let plan = plan_renames(&root, &names(&["a", "b"]), &names(&["b", "a"])).unwrap();
        assert_eq!(plan.len(), 2);
        let plan = plan_renames(&root, &names(&["a", "b"]), &names(&["a", "c"])).unwrap();
        assert_eq!(plan.len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn swap_works() {
        let root = scratch("rename-swap");
        fs::write(root.join("a"), "A").unwrap();
        fs::write(root.join("b"), "B").unwrap();
        let plan = plan_renames(&root, &names(&["a", "b"]), &names(&["b", "a"])).unwrap();
        apply_renames(&plan).unwrap();
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "B");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "A");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_apply_rolls_back() {
        let root = scratch("rename-rollback");
        fs::write(root.join("a"), "A").unwrap();
        fs::write(root.join("b"), "B").unwrap();
        // Second source does not exist: phase 1 fails after "a" was moved aside.
        let plan = vec![(root.join("a"), root.join("x")), (root.join("missing"), root.join("y"))];
        assert!(apply_renames(&plan).is_err());
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "A");
        assert!(!root.join("x").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
