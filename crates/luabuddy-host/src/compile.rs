//! Compiles mods' Lua away from the game's thread and keeps what it compiled.
//!
//! Kahlua's compiler, `LexState.compile`, keeps its working state in the objects
//! one compilation creates. Its static fields are tables filled when the class
//! initializes, plus two file names that every chunk's own names overwrite
//! here. Independent files therefore compile on any attached thread. The
//! closure is still made on the game's thread, because its constructor
//! consults the game's event state, exactly as `LuaCompiler.loadstring` does.
//!
//! A compiled prototype never changes afterwards, so the one compiled from a
//! file's exact text, under its exact name, serves every later load in this
//! process. Anything else, such as an edited file, is a different key.

use crate::lua::{self, Context, Result, Value};
use jni::{
    JNIEnv,
    objects::{GlobalRef, JClass, JMethodID, JStaticFieldID, JStaticMethodID},
    signature::{Primitive, ReturnType},
    sys::jvalue,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Identifies one compilation: the chunk's name and the exact text compiled.
pub type Key = [u8; 32];

pub fn key(filename: &str, text: &str) -> Key {
    let mut hash = Sha256::new();
    hash.update((filename.len() as u64).to_le_bytes());
    hash.update(filename.as_bytes());
    hash.update(text.as_bytes());
    hash.finalize().into()
}

/// The game's classes compilation uses, resolved on the game's thread, where
/// its class loader is the one in use.
struct Handles {
    stream: GlobalRef,
    stream_new: JMethodID,
    reader: GlobalRef,
    reader_new: JMethodID,
    buffered: GlobalRef,
    buffered_new: JMethodID,
    read: JMethodID,
    lexer: GlobalRef,
    compile: JStaticMethodID,
    closure: GlobalRef,
    closure_new: JMethodID,
    compiler: GlobalRef,
    rewrite: JStaticFieldID,
}

static HANDLES: OnceLock<Option<Handles>> = OnceLock::new();

/// A compilation that is done, or under way on some thread.
enum Slot {
    Ready(GlobalRef),
    Compiling,
}

/// Compilations by key; the condition is signalled whenever one finishes.
static COMPILED: OnceLock<(Mutex<HashMap<Key, Slot>>, Condvar)> = OnceLock::new();

fn compiled() -> MutexGuard<'static, HashMap<Key, Slot>> {
    let (slots, _) = COMPILED.get_or_init(Default::default);
    slots.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether this game's compiler can be called directly. Call it on the game's
/// thread before handing work to others; without it, compile as before.
pub fn available(env: &mut JNIEnv<'_>) -> bool {
    HANDLES
        .get_or_init(|| {
            if env.exception_check().unwrap_or(true) {
                return None;
            }
            let handles = env.with_local_frame(16, resolve).ok();
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            handles
        })
        .is_some()
}

fn handles() -> Option<&'static Handles> {
    HANDLES.get().and_then(Option::as_ref)
}

fn resolve(env: &mut JNIEnv<'_>) -> jni::errors::Result<Handles> {
    let class = |env: &mut JNIEnv<'_>, name: &str| -> jni::errors::Result<GlobalRef> {
        let class = env.find_class(name)?;
        env.new_global_ref(class)
    };
    let stream = class(env, "java/io/ByteArrayInputStream")?;
    let reader = class(env, "java/io/InputStreamReader")?;
    let buffered = class(env, "java/io/BufferedReader")?;
    let lexer = class(env, "org/luaj/kahluafork/compiler/LexState")?;
    let closure = class(env, "se/krka/kahlua/vm/LuaClosure")?;
    let compiler = class(env, "se/krka/kahlua/luaj/compiler/LuaCompiler")?;
    Ok(Handles {
        stream_new: env.get_method_id(as_class(&stream), "<init>", "([B)V")?,
        reader_new: env.get_method_id(as_class(&reader), "<init>", "(Ljava/io/InputStream;)V")?,
        buffered_new: env.get_method_id(as_class(&buffered), "<init>", "(Ljava/io/Reader;)V")?,
        read: env.get_method_id(as_class(&buffered), "read", "()I")?,
        compile: env.get_static_method_id(
            as_class(&lexer),
            "compile",
            "(ILjava/io/Reader;Ljava/lang/String;Ljava/lang/String;)Lse/krka/kahlua/vm/Prototype;",
        )?,
        closure_new: env.get_method_id(
            as_class(&closure),
            "<init>",
            "(Lse/krka/kahlua/vm/Prototype;Lse/krka/kahlua/vm/KahluaTable;)V",
        )?,
        rewrite: env.get_static_field_id(as_class(&compiler), "rewriteEvents", "Z")?,
        stream,
        reader,
        buffered,
        lexer,
        closure,
        compiler,
    })
}

fn as_class(reference: &GlobalRef) -> &JClass<'static> {
    reference.as_obj().into()
}

/// Whether this key was compiled already, or is being compiled now.
pub fn known(key: &Key) -> bool {
    compiled().contains_key(key)
}

/// Counts releases, so work begun before one keeps nothing after it.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The current generation, to hand to [`retain`] after a pass.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Keeps only the prototypes for these keys, so files no longer selected or
/// since edited are released, unless everything was released since `since`.
pub fn retain(keys: &std::collections::HashSet<Key>, since: u64) {
    let mut slots = compiled();
    if generation() != since {
        return;
    }
    let released = slots
        .extract_if(|key, slot| matches!(slot, Slot::Ready(_)) && !keys.contains(key))
        .collect::<Vec<_>>();
    // Deleting the references can wait for the lock to be free.
    drop(slots);
    drop(released);
}

/// Releases every kept prototype; compilations under way keep nothing.
pub fn clear() {
    let mut slots = compiled();
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let released = slots
        .extract_if(|_, slot| matches!(slot, Slot::Ready(_)))
        .collect::<Vec<_>>();
    drop(slots);
    drop(released);
}

/// One file's compilation, reused or made now.
pub struct Chunk {
    pub prototype: Result<GlobalRef>,
    pub took: Duration,
    pub reused: bool,
}

/// Compiles the text on this thread, which must be attached to the JVM, the
/// way `LuaCompiler.loadstring` does, minus the closure. Reuses an earlier
/// compilation of the same key, waiting for one under way on another thread,
/// and keeps a new one for later.
pub fn chunk(env: &mut JNIEnv<'_>, filename: &str, text: &str) -> Chunk {
    let key = key(filename, text);
    let (_, finished) = COMPILED.get_or_init(Default::default);
    let mut slots = compiled();
    loop {
        match slots.get(&key) {
            Some(Slot::Ready(prototype)) => {
                return Chunk {
                    prototype: Ok(prototype.clone()),
                    took: Duration::ZERO,
                    reused: true,
                };
            }
            Some(Slot::Compiling) => {
                slots = finished.wait(slots).unwrap_or_else(PoisonError::into_inner);
            }
            None => break,
        }
    }
    slots.insert(key, Slot::Compiling);
    let since = generation();
    drop(slots);
    // Whatever happens, waiting threads must hear that this one is done.
    let claim = Claim { key, finished };
    let started = Instant::now();
    let prototype = prototype(env, filename, text);
    let took = started.elapsed();
    if let Ok(prototype) = &prototype {
        let mut slots = compiled();
        if generation() == since {
            slots.insert(key, Slot::Ready(prototype.clone()));
        }
    }
    drop(claim);
    Chunk {
        prototype,
        took,
        reused: false,
    }
}

/// Withdraws an unfinished claim on a key and wakes those waiting for it.
struct Claim {
    key: Key,
    finished: &'static Condvar,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut slots = compiled();
        if matches!(slots.get(&self.key), Some(Slot::Compiling)) {
            slots.remove(&self.key);
        }
        drop(slots);
        self.finished.notify_all();
    }
}

fn prototype(env: &mut JNIEnv<'_>, filename: &str, text: &str) -> Result<GlobalRef> {
    let handles = handles().ok_or("The game's Lua compiler is unavailable")?;
    match env.with_local_frame(16, |env| {
        // loadstring encodes the text as UTF-8 and decodes it with the default
        // charset; a Rust string's bytes are that same encoding. The lexer reads
        // one character at a time, so the same decoder is buffered.
        let bytes = env.byte_array_from_slice(text.as_bytes())?;
        // SAFETY: each ID was resolved on the class it is used with, and the
        // arguments match its descriptor.
        let stream = unsafe {
            env.new_object_unchecked(
                as_class(&handles.stream),
                handles.stream_new,
                &[jvalue { l: bytes.as_raw() }],
            )
        }?;
        let decoder = unsafe {
            env.new_object_unchecked(
                as_class(&handles.reader),
                handles.reader_new,
                &[jvalue { l: stream.as_raw() }],
            )
        }?;
        let reader = unsafe {
            env.new_object_unchecked(
                as_class(&handles.buffered),
                handles.buffered_new,
                &[jvalue {
                    l: decoder.as_raw(),
                }],
            )
        }?;
        let first = unsafe {
            env.call_method_unchecked(
                &reader,
                handles.read,
                ReturnType::Primitive(Primitive::Int),
                &[],
            )
        }?
        .i()?;
        let name = env.new_string(filename)?;
        let prototype = unsafe {
            env.call_static_method_unchecked(
                as_class(&handles.lexer),
                handles.compile,
                ReturnType::Object,
                &[
                    jvalue { i: first },
                    jvalue { l: reader.as_raw() },
                    jvalue { l: name.as_raw() },
                    jvalue { l: name.as_raw() },
                ],
            )
        }?
        .l()?;
        lua::source_metadata(env, &prototype, &name)?;
        env.new_global_ref(prototype)
    }) {
        Ok(prototype) => Ok(prototype),
        Err(error) => Err(lua::failure(env, error)),
    }
}

/// Whether the game's event rewriting is switched on. The game sets it while it
/// reloads a file of its own and leaves it on when that file fails to compile.
/// A closure made while it is on replaces registered callbacks whose function
/// matches by file and name; the prototype's names then decide what matches,
/// so a source compiled ahead, already named after its file, must instead be
/// compiled and named on the game's thread, in the order `loadstring` uses.
pub fn rewriting(context: &mut Context<'_, '_>) -> bool {
    let Some(handles) = handles() else {
        return false;
    };
    context
        .jni(|env| {
            env.get_static_field_unchecked(
                as_class(&handles.compiler),
                handles.rewrite,
                jni::signature::JavaType::Primitive(Primitive::Boolean),
            )?
            .z()
        })
        .unwrap_or(true)
}

/// Makes the closure the game's loader would, bound to the current environment.
/// Call it on the game's thread.
pub fn closure(context: &mut Context<'_, '_>, prototype: &GlobalRef) -> Result<Value> {
    let handles = handles().ok_or("The game's Lua compiler is unavailable")?;
    let environment = context.environment.clone();
    context.jni(|env| {
        // SAFETY: the constructor was resolved on LuaClosure with this descriptor;
        // the prototype is one and the environment is the game's KahluaTable.
        let closure = unsafe {
            env.new_object_unchecked(
                as_class(&handles.closure),
                handles.closure_new,
                &[
                    jvalue {
                        l: prototype.as_obj().as_raw(),
                    },
                    jvalue {
                        l: environment.object().as_raw(),
                    },
                ],
            )
        }?;
        Value::retain(env, closure)
    })
}
