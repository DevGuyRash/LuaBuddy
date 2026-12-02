use crate::jvmti::{CallbackEnv, Jvmti};
use jni::objects::GlobalRef;
use jni::objects::{JClass, JObject, JValue};
use jni::sys::{JNIEnv as RawJni, jclass, jobject};
use jni::{JNIEnv, NativeMethod};
use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

const CALLABLE: u8 = 1;
const EVENT: u8 = 2;
const WORKSHOP: u8 = 4;
const ALL: u8 = CALLABLE | EVENT | WORKSHOP;
/// Targets whose system-loader definition was transformed.
static TRANSFORMED: AtomicU8 = AtomicU8::new(0);
/// Targets whose system-loader definition was transformed or left unchanged.
static LOADED: AtomicU8 = AtomicU8::new(0);
static REGISTERED: AtomicU8 = AtomicU8::new(0);
/// Transformed targets whose registration succeeded or failed.
static PREPARED: AtomicU8 = AtomicU8::new(0);
static LOAD_STOPPED: AtomicBool = AtomicBool::new(false);
static PREPARE_STOPPED: AtomicBool = AtomicBool::new(false);
static LOADER: OnceLock<GlobalRef> = OnceLock::new();

pub(crate) fn ready() -> bool {
    REGISTERED.load(Ordering::Acquire) & CALLABLE != 0
}

pub(crate) fn event_ready() -> bool {
    REGISTERED.load(Ordering::Acquire) & EVENT != 0
}

pub(crate) fn workshop_ready() -> bool {
    REGISTERED.load(Ordering::Acquire) & WORKSHOP != 0
}

pub(crate) fn loaded_system_class<'a>(
    env: &mut JNIEnv<'a>,
    name: &str,
) -> jni::errors::Result<JClass<'a>> {
    let loader = LOADER
        .get()
        .ok_or(jni::errors::Error::NullPtr("system game classloader"))?;
    let name = env.new_string(name)?;
    let class = env
        .call_method(
            loader.as_obj(),
            "findLoadedClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )?
        .l()?;
    Ok(JClass::from(class))
}

/// Stops each class notification once no bridge target can still need it:
/// loads after every target's system-loader definition, and preparations after
/// every transformed target has registered or failed to.
fn settle(jvmti: &Jvmti) {
    if LOADED.load(Ordering::Acquire) != ALL {
        return;
    }
    if !LOAD_STOPPED.swap(true, Ordering::AcqRel)
        && let Err(error) = jvmti.class_load_events(false)
    {
        eprintln!("[LuaBuddy native bridge] could not stop class load notifications: {error}");
    }
    let transformed = TRANSFORMED.load(Ordering::Acquire);
    if PREPARED.load(Ordering::Acquire) & transformed == transformed
        && !PREPARE_STOPPED.swap(true, Ordering::AcqRel)
        && let Err(error) = jvmti.class_prepare_events(false)
    {
        eprintln!("[LuaBuddy native bridge] could not stop class prepare notifications: {error}");
    }
}

pub(crate) fn expect_system_loader(env: &mut JNIEnv<'_>, jvmti: &Jvmti) -> Result<(), String> {
    let system = env
        .call_static_method(
            "java/lang/ClassLoader",
            "getSystemClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[],
        )
        .and_then(|v| v.l())
        .map_err(|e| e.to_string())?;
    if system.is_null() {
        return Err("system game classloader is unavailable".to_owned());
    }
    let loader = env.new_global_ref(system).map_err(|e| e.to_string())?;
    // Start delivery before publishing the loader so concurrent definitions
    // cannot see an approved loader while the hook is still disabled.
    jvmti.class_load_events(true)?;
    LOADER
        .set(loader)
        .map_err(|_| "system classloader already prepared".to_owned())
}

pub(crate) unsafe extern "system" fn class_load(
    raw: CallbackEnv,
    jni: *mut RawJni,
    redefined: jclass,
    loader: jobject,
    name: *const c_char,
    _domain: jobject,
    length: i32,
    bytes: *const u8,
    new_length: *mut i32,
    new_bytes: *mut *mut u8,
) {
    let result = std::panic::catch_unwind(|| -> Result<(), String> {
        if name.is_null() {
            return Ok(());
        }
        // SAFETY: JVMTI supplies a NUL-terminated internal class name.
        let target = match unsafe { CStr::from_ptr(name) }.to_bytes() {
            b"zombie/Lua/LuaEventManager" => CALLABLE,
            b"zombie/Lua/Event" => EVENT,
            b"zombie/core/znet/SteamWorkshop" => WORKSHOP,
            _ => return Ok(()),
        };
        let expected_loader = LOADER
            .get()
            .ok_or("game class loaded before native bridge was prepared")?;
        // SAFETY: JNI IsSameObject is valid in this callback and calls no host code.
        let env = unsafe { JNIEnv::from_raw(jni) }.map_err(|e| e.to_string())?;
        // SAFETY: ClassFileLoadHook supplies this callback-local classloader handle.
        let loader = unsafe { JObject::from_raw(loader) };
        if !env
            .is_same_object(loader, expected_loader.as_obj())
            .map_err(|e| e.to_string())?
        {
            return Err("unsupported native bridge classloader".to_owned());
        }
        if !redefined.is_null() {
            return Err("native bridge requires initial class definition".to_owned());
        }
        if length <= 0
            || length > 16 * 1024 * 1024
            || bytes.is_null()
            || new_length.is_null()
            || new_bytes.is_null()
        {
            return Err("invalid classfile hook inputs".to_owned());
        }
        if LOADED.load(Ordering::Acquire) & target != 0 {
            return Err("duplicate native bridge classloader rejected".to_owned());
        }
        // SAFETY: The environment belongs to the current ClassFileLoadHook callback.
        let jvmti = unsafe { Jvmti::from_raw(raw) };
        // The system loader defines this class once: whether or not it can be
        // transformed, its target is settled.
        let outcome = transform(&jvmti, target, length, bytes, new_length, new_bytes);
        if let Err(error) = &outcome
            && target == WORKSHOP
        {
            crate::download_events::rejected(error);
        }
        LOADED.fetch_or(target, Ordering::AcqRel);
        settle(&jvmti);
        outcome
    });
    match result {
        Ok(Ok(())) => (),
        Ok(Err(error)) => eprintln!("[LuaBuddy native bridge] rejected: {error}"),
        Err(_) => eprintln!("[LuaBuddy native bridge] class hook panic contained"),
    }
}

fn transform(
    jvmti: &Jvmti,
    target: u8,
    length: i32,
    bytes: *const u8,
    new_length: *mut i32,
    new_bytes: *mut *mut u8,
) -> Result<(), String> {
    // SAFETY: class_load checked the pointer and positive bounded length that
    // JVMTI guarantees initialized for this callback.
    let original = unsafe { std::slice::from_raw_parts(bytes, length as usize) };
    let transformed = match target {
        EVENT => crate::classfile::native_event(original)?,
        WORKSHOP => crate::classfile::native_workshop(original)?,
        _ => crate::classfile::native_callable(original)?,
    };
    // This definition cannot prepare until its load hook returns.
    jvmti.class_prepare_events(true)?;
    let allocation = jvmti.allocate(transformed.len())?;
    // SAFETY: Allocate returned disjoint writable storage of transformed.len().
    // JVMTI takes ownership of that allocation through these output fields.
    unsafe {
        std::ptr::copy_nonoverlapping(transformed.as_ptr(), allocation, transformed.len());
        *new_length = transformed.len() as i32;
        *new_bytes = allocation;
    }
    TRANSFORMED.fetch_or(target, Ordering::AcqRel);
    Ok(())
}

pub(crate) unsafe extern "system" fn class_prepare(
    raw: CallbackEnv,
    jni: *mut RawJni,
    _thread: jobject,
    class: jclass,
) {
    let pending = TRANSFORMED.load(Ordering::Acquire) & !PREPARED.load(Ordering::Acquire);
    if pending == 0 {
        return;
    }
    let result = std::panic::catch_unwind(|| -> Result<(), String> {
        // SAFETY: Both handles are valid for this ClassPrepare callback.
        let mut env = unsafe { JNIEnv::from_raw(jni) }.map_err(|e| e.to_string())?;
        // SAFETY: raw is the callback's JVMTI environment.
        let jvmti = unsafe { Jvmti::from_raw(raw) };
        let target = match jvmti.class_signature(class)?.as_str() {
            "Lzombie/Lua/LuaEventManager;" if pending & CALLABLE != 0 => CALLABLE,
            "Lzombie/Lua/Event;" if pending & EVENT != 0 => EVENT,
            "Lzombie/core/znet/SteamWorkshop;" if pending & WORKSHOP != 0 => WORKSHOP,
            _ => return Ok(()),
        };
        // SAFETY: ClassPrepare supplies a live local jclass reference.
        let class = unsafe { JClass::from_raw(class) };
        let expected = LOADER
            .get()
            .ok_or("Native bridge has no approved defining loader")?;
        let loader = env
            .call_method(&class, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .and_then(|value| value.l())
            .map_err(|error| error.to_string())?;
        if !env
            .is_same_object(&loader, expected.as_obj())
            .map_err(|error| error.to_string())?
        {
            return Ok(());
        }
        let registered = register(&mut env, &class, target);
        if registered.is_ok() {
            REGISTERED.fetch_or(target, Ordering::AcqRel);
        }
        PREPARED.fetch_or(target, Ordering::AcqRel);
        settle(&jvmti);
        registered
    });
    match result {
        Ok(Ok(())) => (),
        Ok(Err(error)) => {
            // SAFETY: This is still the active ClassPrepare callback's JNI environment.
            unsafe { clear_prepare_exception(jni) };
            eprintln!("[LuaBuddy native bridge] registration failed: {error}");
        }
        Err(_) => {
            // SAFETY: This is still the active ClassPrepare callback's JNI environment.
            unsafe { clear_prepare_exception(jni) };
            eprintln!("[LuaBuddy native bridge] registration panic contained");
        }
    }
}

fn register(env: &mut JNIEnv<'_>, class: &JClass<'_>, target: u8) -> Result<(), String> {
    match target {
        EVENT => crate::events::register(env, class),
        WORKSHOP => crate::download_events::register(env, class),
        _ => {
            env.register_native_methods(
                class,
                &[NativeMethod {
                    name: crate::callables::METHOD_NAME.into(),
                    sig: crate::callables::DESCRIPTOR.into(),
                    fn_ptr: native_call as *mut c_void,
                }],
            )
            .map_err(|e| e.to_string())?;
            crate::callables::native_ready();
            Ok(())
        }
    }
}

/// # Safety
/// `jni` is the current ClassPrepare callback's live, thread-local JNI environment.
unsafe fn clear_prepare_exception(jni: *mut RawJni) {
    // SAFETY: Called only before returning from the active ClassPrepare callback.
    if let Ok(env) = unsafe { JNIEnv::from_raw(jni) }
        && matches!(env.exception_check(), Ok(true))
    {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
}

unsafe extern "system" fn native_call(
    jni: *mut RawJni,
    receiver: jobject,
    frame: jobject,
    count: i32,
) -> i32 {
    let outcome = std::panic::catch_unwind(|| -> Result<i32, String> {
        // SAFETY: The JVM calls the registered native with valid JNI local handles.
        let mut env = unsafe { JNIEnv::from_raw(jni) }.map_err(|e| e.to_string())?;
        // SAFETY: Instance native methods always receive a non-null this reference.
        let receiver = unsafe { JObject::from_raw(receiver) };
        if frame.is_null() {
            return Err("null Kahlua native frame".to_owned());
        }
        // SAFETY: The JNI signature declares a LuaCallFrame local reference.
        let frame = unsafe { JObject::from_raw(frame) };
        crate::callables::invoke(&mut env, &receiver, &frame, count)
    });
    match outcome {
        Ok(Ok(count)) => count,
        error => {
            let message = match error {
                Ok(Err(message)) => message,
                Err(_) => "Rust callable panic contained".to_owned(),
                Ok(Ok(_)) => unreachable!(),
            };
            // SAFETY: The JNI native invocation remains active on this thread.
            if let Ok(mut env) = unsafe { JNIEnv::from_raw(jni) }
                && matches!(env.exception_check(), Ok(false))
            {
                let _ = env.throw_new("java/lang/IllegalStateException", message);
            }
            0
        }
    }
}
