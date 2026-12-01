//! Observes the game's own Workshop download callbacks through the native
//! bridge: the fingerprint-checked bodies stay as private methods and run
//! unchanged after Rust records the result.

use crate::classfile::Target;
use crate::steam;
use jni::objects::{GlobalRef, JClass, JMethodID, JObject};
use jni::signature::{Primitive, ReturnType};
use jni::sys::{JNIEnv as RawJni, jint, jlong, jobject, jvalue};
use jni::{JNIEnv, NativeMethod};
use std::ffi::c_void;
use std::sync::OnceLock;

pub(crate) const CLASS: &str = "zombie/core/znet/SteamWorkshop";
pub(crate) const TARGETS: [Target; 2] = [
    Target {
        name: "onItemDownloaded",
        descriptor: "(J)V",
        original: Some("luabuddy$onItemDownloaded"),
    },
    Target {
        name: "onItemNotDownloaded",
        descriptor: "(JI)V",
        original: Some("luabuddy$onItemNotDownloaded"),
    },
];

struct Callbacks {
    downloaded: JMethodID,
    not_downloaded: JMethodID,
    _class: GlobalRef,
}

static CALLBACKS: OnceLock<Callbacks> = OnceLock::new();
static REJECTION: OnceLock<String> = OnceLock::new();

pub(crate) fn installed() -> bool {
    crate::bridge::workshop_ready()
}

pub(crate) fn verify(target: &Target, bytecodes: &[u8]) -> Result<(), String> {
    let fingerprint = crate::layout::fingerprint(bytecodes);
    if !crate::layout::approved(CLASS, target.name, target.descriptor, &fingerprint)? {
        return Err(format!(
            "Unsupported Workshop callback {} fingerprint {fingerprint}",
            target.name
        ));
    }
    Ok(())
}

/// Remembers why the bridge left the class untransformed, for the startup report.
pub(crate) fn rejected(error: &str) {
    let _ = REJECTION.set(error.to_owned());
}

/// Called only for the transformed SteamWorkshop class in the approved system loader.
pub(crate) fn register(env: &mut JNIEnv<'_>, class: &JClass<'_>) -> Result<(), String> {
    let [downloaded, not_downloaded] = &TARGETS;
    let original = |env: &mut JNIEnv<'_>, target: &Target| {
        env.get_method_id(
            class,
            target
                .original
                .ok_or("Workshop callback has no retained body")?,
            target.descriptor,
        )
        .map_err(|e| e.to_string())
    };
    let callbacks = Callbacks {
        downloaded: original(env, downloaded)?,
        not_downloaded: original(env, not_downloaded)?,
        _class: env.new_global_ref(class).map_err(|e| e.to_string())?,
    };
    // Publish valid IDs before RegisterNatives can expose the entrypoints. The
    // global class reference keeps both IDs valid through JVM shutdown.
    CALLBACKS
        .set(callbacks)
        .map_err(|_| "Workshop download bridge already registered")?;
    env.register_native_methods(
        class,
        &[
            NativeMethod {
                name: downloaded.name.into(),
                sig: downloaded.descriptor.into(),
                fn_ptr: on_downloaded as *mut c_void,
            },
            NativeMethod {
                name: not_downloaded.name.into(),
                sig: not_downloaded.descriptor.into(),
                fn_ptr: on_not_downloaded as *mut c_void,
            },
        ],
    )
    .map_err(|e| e.to_string())?;
    steam::download_observer_ready();
    Ok(())
}

/// Defines the game's SteamWorkshop class now, which the bridge transforms as
/// it loads, and reports whether its download callbacks are observed.
pub(crate) fn prepare(env: &mut JNIEnv<'_>) -> Result<(), String> {
    env.find_class(CLASS).map_err(|e| e.to_string())?;
    if installed() {
        return Ok(());
    }
    Err(REJECTION
        .get()
        .cloned()
        .unwrap_or_else(|| "the Workshop download callbacks were not registered".into()))
}

fn record(item: jlong, result: i32) {
    let outcome = std::panic::catch_unwind(|| -> Result<(), String> {
        let item = steam::ItemId::new(item as u64).map_err(|e| e.to_string())?;
        steam::record_download_result(item, result).map_err(|e| e.to_string())
    });
    match outcome {
        Ok(Ok(())) => (),
        Ok(Err(error)) => eprintln!("[LuaBuddy] Workshop download notification ignored: {error}"),
        Err(_) => eprintln!("[LuaBuddy] Workshop download notification panic contained"),
    }
}

/// Runs the retained original body exactly once and leaves any exception it
/// raises pending for the game's caller.
fn forward(
    jni: *mut RawJni,
    receiver: jobject,
    method: fn(&Callbacks) -> JMethodID,
    arguments: &[jvalue],
) {
    let outcome = std::panic::catch_unwind(|| -> Result<(), String> {
        // SAFETY: The JVM calls the registered native with its thread-local
        // JNI environment.
        let mut env = unsafe { JNIEnv::from_raw(jni) }.map_err(|e| e.to_string())?;
        // SAFETY: Instance natives always receive a live, non-null receiver.
        let receiver = unsafe { JObject::from_raw(receiver) };
        let callbacks = CALLBACKS
            .get()
            .ok_or("Workshop download bridge unavailable")?;
        // SAFETY: The private original is resolved on the same class, pinned by
        // _class, and has exactly the registered descriptor these arguments match.
        unsafe {
            env.call_method_unchecked(
                &receiver,
                method(callbacks),
                ReturnType::Primitive(Primitive::Void),
                arguments,
            )
        }
        .map(drop)
        .map_err(|e| e.to_string())
    });
    // SAFETY: The native call still owns this JNI environment. Never replace
    // or clear an exception raised by the original callback.
    if !matches!(outcome, Ok(Ok(())))
        && let Ok(env) = unsafe { JNIEnv::from_raw(jni) }
        && !matches!(env.exception_check(), Ok(true))
    {
        eprintln!("[LuaBuddy] Workshop download callback failed: {outcome:?}");
    }
}

unsafe extern "system" fn on_downloaded(jni: *mut RawJni, receiver: jobject, item: jlong) {
    record(item, 1);
    forward(
        jni,
        receiver,
        |callbacks| callbacks.downloaded,
        &[jvalue { j: item }],
    );
}

unsafe extern "system" fn on_not_downloaded(
    jni: *mut RawJni,
    receiver: jobject,
    item: jlong,
    result: jint,
) {
    record(item, result);
    forward(
        jni,
        receiver,
        |callbacks| callbacks.not_downloaded,
        &[jvalue { j: item }, jvalue { i: result }],
    );
}
