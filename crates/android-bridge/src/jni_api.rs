//! JNI entry points for `de.lolle.mpfm.Native`: one `call` function; see `Engine::call`.

use crate::Engine;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::sync::{Mutex, OnceLock};

fn engine() -> &'static Mutex<Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(Engine::default()))
}

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(|s| s.into()).unwrap_or_default()
}

/// Sets the app-private home, config and cache folders (once, before anything else).
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_init(mut env: JNIEnv, _: JClass, home: JString, config: JString, cache: JString) {
    let (home, config, cache) = (text(&mut env, &home), text(&mut env, &config), text(&mut env, &cache));
    core_config::set_base_dirs(core_config::BaseDirs { home: home.into(), config: config.into(), cache: cache.into() });
}

/// `args` are joined by the unit separator (U+001F).
#[no_mangle]
pub extern "system" fn Java_de_lolle_mpfm_Native_call(mut env: JNIEnv, _: JClass, cmd: JString, args: JString) -> jstring {
    let cmd = text(&mut env, &cmd);
    let args = text(&mut env, &args);
    let args: Vec<String> = if args.is_empty() { Vec::new() } else { args.split('\u{1f}').map(str::to_owned).collect() };
    let out = match engine().lock() {
        Ok(mut e) => e.call(&cmd, &args),
        Err(_) => "!engine is not available".to_owned(),
    };
    env.new_string(out).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
