//! JNI entry points for `de.lolle.mpfm.Native`. All state lives in one process-wide engine.

use crate::{encode_listing, encode_tasks, list_dir, Engine};
use core_app::tasks::OpKind;
use jni::objects::{JClass, JString};
use jni::sys::{jint, jlong, jstring};
use jni::JNIEnv;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

fn engine() -> &'static Mutex<Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(Engine::default()))
}

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|s| s.into()).unwrap_or_default()
}

fn out(env: &mut JNIEnv, s: &str) -> jstring {
    env.new_string(s).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Sets the app-private home, config and cache folders (once, before anything else).
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_init(mut env: JNIEnv, _: JClass, home: JString, config: JString, cache: JString) {
    let (home, config, cache) = (text(&mut env, &home), text(&mut env, &config), text(&mut env, &cache));
    core_config::set_base_dirs(core_config::BaseDirs { home: home.into(), config: config.into(), cache: cache.into() });
}

/// The entries of a folder, or a line starting with `!` and the error.
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_listDir(mut env: JNIEnv, _: JClass, dir: JString, column: jint, descending: jint) -> jstring {
    let dir = text(&mut env, &dir);
    let result = match list_dir(std::path::Path::new(&dir), column.max(0) as usize, descending != 0) {
        Ok(entries) => encode_listing(&entries),
        Err(e) => format!("!{e}"),
    };
    out(&mut env, &result)
}

/// Queues a copy (`kind` 0), move (1) or delete (2) of newline-separated paths; returns the task id.
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_submit(mut env: JNIEnv, _: JClass, kind: jint, sources: JString, dest: JString) -> jlong {
    let kind = match kind {
        0 => OpKind::Copy,
        1 => OpKind::Move,
        _ => OpKind::Delete,
    };
    let sources: Vec<PathBuf> = text(&mut env, &sources).lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
    let dest = PathBuf::from(text(&mut env, &dest));
    engine().lock().map_or(0, |mut e| e.submit(kind, sources, dest)) as jlong
}

#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_cancel(_: JNIEnv, _: JClass, id: jlong) {
    if let Ok(mut e) = engine().lock() {
        e.cancel(id as u64);
    }
}

/// The task list as text (see `encode_tasks`).
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_pollTasks(mut env: JNIEnv, _: JClass) -> jstring {
    let text = engine().lock().map(|mut e| encode_tasks(&e.poll())).unwrap_or_default();
    out(&mut env, &text)
}
