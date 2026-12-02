//! Compiles mods' Lua away from the game's thread and keeps what it compiled.
//!
//! Kahlua's compiler, `LexState.compile`, keeps its working state in the objects
//! one compilation creates. Its static fields are tables filled when the class
//! initializes, plus two file names that every chunk's own names overwrite
//! here. Independent files therefore compile on any attached thread. The
//! closure is still made on the game's thread, because its constructor
//! consults the game's event state, exactly as `LuaCompiler.loadstring` does.
//!
//! Each filename keeps its last successfully compiled text. A changed input
//! gets a fresh prototype, and a failed patched edit can still reuse the
//! published version. Returning to the menu releases the slots.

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
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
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

/// Keep the last successful compilation for each filename. A worker holding
/// a removed slot can finish without putting it back into the cache.
#[derive(Default)]
pub struct Slot(Mutex<Option<(Key, GlobalRef)>>);

type Slots = HashMap<String, Arc<Slot>>;
static COMPILED: OnceLock<Mutex<Slots>> = OnceLock::new();

fn compiled() -> MutexGuard<'static, Slots> {
    COMPILED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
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
        lua::global(env, class)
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

/// Counts releases, so a pass begun before one claims and publishes nothing after it.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The current generation, to hand to [`ahead_slot`] and [`retain`] for a pass.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Release paths no longer selected before starting this pass.
pub fn retain(filenames: &std::collections::HashSet<&str>, since: u64) {
    let mut slots = compiled();
    if generation() == since {
        let released: Vec<_> = slots
            .extract_if(|name, _| !filenames.contains(name.as_str()))
            .collect();
        drop(slots);
        drop(released);
    }
}

/// A pass retired before this lock was taken cannot claim a new slot.
pub fn ahead_slot(filename: &str, since: u64) -> Option<Arc<Slot>> {
    let mut slots = compiled();
    (generation() == since).then(|| slot(&mut slots, filename))
}

fn slot(slots: &mut Slots, filename: &str) -> Arc<Slot> {
    slots.entry(filename.to_owned()).or_default().clone()
}

/// Releases every kept prototype. A worker still compiling holds its own slot,
/// which is no longer reachable, so it publishes into nothing.
pub fn clear() {
    let mut slots = compiled();
    GENERATION.fetch_add(1, Ordering::AcqRel);
    let released = std::mem::take(&mut *slots);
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
/// way `LuaCompiler.loadstring` does, minus the closure. Reuses the file's
/// compilation of exactly this text, waiting for one under way on another
/// thread, and keeps a new one for later.
pub fn chunk(env: &mut JNIEnv<'_>, filename: &str, text: &str) -> Chunk {
    let slot = slot(&mut compiled(), filename);
    slot.compile(env, filename, text)
}

impl Slot {
    /// Reuses this file's kept compilation of the same text or makes and keeps one.
    pub fn compile(&self, env: &mut JNIEnv<'_>, filename: &str, text: &str) -> Chunk {
        let mut ready = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = key(filename, text);
        if let Some((previous, prototype)) = &*ready
            && previous == &key
        {
            return Chunk {
                prototype: Ok(prototype.clone()),
                took: Duration::ZERO,
                reused: true,
            };
        }
        let chunk = compile(env, filename, text);
        if let Ok(prototype) = &chunk.prototype {
            *ready = Some((key, prototype.clone()));
        }
        chunk
    }
}

fn compile(env: &mut JNIEnv<'_>, filename: &str, text: &str) -> Chunk {
    let started = Instant::now();
    let prototype = prototype(env, filename, text);
    Chunk {
        prototype,
        took: started.elapsed(),
        reused: false,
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
        lua::global(env, prototype)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_abandoned_join_cannot_acquire_or_republish_a_slot_after_menu_entry() {
        let since = generation();
        let held = ahead_slot("same.lua", since).unwrap();
        clear();
        assert!(ahead_slot("delayed.lua", since).is_none());
        let current = ahead_slot("same.lua", generation()).unwrap();
        assert!(!Arc::ptr_eq(&held, &current));
        retain(&Default::default(), since);
        assert!(Arc::ptr_eq(
            &current,
            &ahead_slot("same.lua", generation()).unwrap()
        ));
        clear();
    }
}
