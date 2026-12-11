//! The base folders can be set by a host without a HOME (its own process, so the global is fresh).

use core_config::{cache_base, config_base, home_dir, set_base_dirs, BaseDirs, Config};
use std::path::PathBuf;

#[test]
fn injected_folders_replace_the_environment() {
    let dirs = BaseDirs { home: "/data/app/home".into(), config: "/data/app/files/config".into(), cache: "/data/app/cache".into() };
    assert!(set_base_dirs(dirs.clone()));
    assert!(!set_base_dirs(dirs), "only the first call counts");
    assert_eq!(home_dir(), Some(PathBuf::from("/data/app/home")));
    assert_eq!(config_base(), Some(PathBuf::from("/data/app/files/config")));
    assert_eq!(cache_base(), Some(PathBuf::from("/data/app/cache")));
    assert_eq!(Config::default_path(), Some(PathBuf::from("/data/app/files/config/multipane-file-manager/settings.toml")));
}
