use jni::{
    JNIEnv,
    objects::{
        GlobalRef, JClass, JFieldID, JMethodID, JObject, JObjectArray, JStaticFieldID,
        JStaticMethodID, JString, JValue,
    },
    signature::{JavaType, Primitive, ReturnType},
    sys::jvalue,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, OnceLock};

static NIL: LazyLock<JObject<'static>> = LazyLock::new(JObject::null);

/// The classes, fields and methods every Lua operation uses, resolved once.
/// Looking each one up by name cost more than the call itself, on every frame.
struct Handles {
    manager: GlobalRef,
    environment: JStaticFieldID,
    thread: JStaticFieldID,
    caller: JStaticFieldID,
    table: GlobalRef,
    rawget: JMethodID,
    rawset: JMethodID,
    kahlua_thread: GlobalRef,
    tableget: JMethodID,
    lua_caller: GlobalRef,
    pcall: JMethodID,
    frame: GlobalRef,
    frame_get: JMethodID,
    frame_push: JMethodID,
    object: GlobalRef,
    boolean: GlobalRef,
    boolean_value: JMethodID,
    yes: GlobalRef,
    no: GlobalRef,
    number: GlobalRef,
    double_value: JMethodID,
    double: GlobalRef,
    double_of: JStaticMethodID,
}

static HANDLES: OnceLock<Handles> = OnceLock::new();
static UNRESOLVED: AtomicBool = AtomicBool::new(false);

/// The resolved handles, or None where this JVM lacks one of them; callers
/// then look each member up by name as before.
fn handles(env: &mut JNIEnv<'_>) -> Option<&'static Handles> {
    if let Some(handles) = HANDLES.get() {
        return Some(handles);
    }
    // A caller's pending exception is left for it; resolving waits for a clean call.
    if UNRESOLVED.load(Ordering::Relaxed) || env.exception_check().unwrap_or(true) {
        return None;
    }
    match env.with_local_frame(32, resolve) {
        Ok(resolved) => {
            // A thread that lost the race drops its own copy.
            let _ = HANDLES.set(resolved);
            HANDLES.get()
        }
        Err(_) => {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            if !UNRESOLVED.swap(true, Ordering::Relaxed) {
                eprintln!("[LuaBuddy] Lua bridge handles are unavailable; using name lookups");
            }
            None
        }
    }
}

fn resolve(env: &mut JNIEnv<'_>) -> jni::errors::Result<Handles> {
    let class = |env: &mut JNIEnv<'_>, name: &str| -> jni::errors::Result<GlobalRef> {
        let class = env.find_class(name)?;
        env.new_global_ref(class)
    };
    let manager = class(env, "zombie/Lua/LuaManager")?;
    let table = class(env, "se/krka/kahlua/vm/KahluaTable")?;
    let thread = class(env, "se/krka/kahlua/vm/KahluaThread")?;
    let caller = class(env, "se/krka/kahlua/integration/LuaCaller")?;
    let frame = class(env, "se/krka/kahlua/vm/LuaCallFrame")?;
    let object = class(env, "java/lang/Object")?;
    let boolean = class(env, "java/lang/Boolean")?;
    let number = class(env, "java/lang/Number")?;
    let double = class(env, "java/lang/Double")?;
    let constant = |env: &mut JNIEnv<'_>, name: &str| -> jni::errors::Result<GlobalRef> {
        let value = env
            .get_static_field(as_class(&boolean), name, "Ljava/lang/Boolean;")?
            .l()?;
        env.new_global_ref(value)
    };
    let yes = constant(env, "TRUE")?;
    let no = constant(env, "FALSE")?;
    let object_type = "Ljava/lang/Object;";
    Ok(Handles {
        environment: env.get_static_field_id(
            as_class(&manager),
            "env",
            "Lse/krka/kahlua/vm/KahluaTable;",
        )?,
        thread: env.get_static_field_id(
            as_class(&manager),
            "thread",
            "Lse/krka/kahlua/vm/KahluaThread;",
        )?,
        caller: env.get_static_field_id(
            as_class(&manager),
            "caller",
            "Lse/krka/kahlua/integration/LuaCaller;",
        )?,
        rawget: env.get_method_id(as_class(&table), "rawget", format!("({object_type}){object_type}"))?,
        rawset: env.get_method_id(as_class(&table), "rawset", format!("({object_type}{object_type})V"))?,
        tableget: env.get_method_id(
            as_class(&thread),
            "tableget",
            format!("({object_type}{object_type}){object_type}"),
        )?,
        pcall: env.get_method_id(
            as_class(&caller),
            "pcall",
            "(Lse/krka/kahlua/vm/KahluaThread;Ljava/lang/Object;[Ljava/lang/Object;)[Ljava/lang/Object;",
        )?,
        frame_get: env.get_method_id(as_class(&frame), "get", "(I)Ljava/lang/Object;")?,
        frame_push: env.get_method_id(as_class(&frame), "push", "(Ljava/lang/Object;)I")?,
        boolean_value: env.get_method_id(as_class(&boolean), "booleanValue", "()Z")?,
        double_value: env.get_method_id(as_class(&number), "doubleValue", "()D")?,
        double_of: env.get_static_method_id(
            as_class(&double),
            "valueOf",
            "(D)Ljava/lang/Double;",
        )?,
        manager,
        table,
        kahlua_thread: thread,
        lua_caller: caller,
        frame,
        object,
        boolean,
        yes,
        no,
        number,
        double,
    })
}

fn as_class(reference: &GlobalRef) -> &JClass<'static> {
    reference.as_obj().into()
}

/// Whether a cached member may be called on this object: it is non-null and
/// an instance of the class that declares the member.
fn instance(env: &mut JNIEnv<'_>, object: &JObject<'_>, class: &GlobalRef) -> bool {
    !object.is_null() && env.is_instance_of(object, as_class(class)).unwrap_or(false)
}

pub type Result<T> = std::result::Result<T, String>;

/// Describes a failed JNI call by the Java exception it left pending, which it
/// clears, or by the error itself when nothing was thrown.
pub fn failure(env: &mut JNIEnv<'_>, error: jni::errors::Error) -> String {
    let mut detail = error.to_string();
    if env.exception_check().unwrap_or(false)
        && let Ok(cause) = env.exception_occurred()
    {
        let _ = env.exception_clear();
        if let Ok(text) = env
            .call_method(&cause, "toString", "()Ljava/lang/String;", &[])
            .and_then(|v| v.l())
            && let Ok(text) = env.get_string(&JString::from(text))
        {
            // The cause says what happened; that something was thrown does not.
            let text = text.to_string_lossy();
            detail = text
                .strip_prefix("se.krka.kahlua.vm.KahluaException: ")
                .unwrap_or(&text)
                .to_owned();
        }
        let _ = env.exception_clear();
    }
    detail
}

/// The first value a Lua call returned, or nil.
pub fn first(values: Vec<Value>) -> Value {
    values.into_iter().next().unwrap_or_default()
}

#[derive(Clone, Debug, Default)]
pub struct Value(pub Option<GlobalRef>);

impl Value {
    /// Keeps a Java object beyond the current JNI frame. Null is nil.
    pub fn retain<'local>(
        env: &JNIEnv<'_>,
        object: impl AsRef<JObject<'local>>,
    ) -> jni::errors::Result<Self> {
        let object = object.as_ref();
        if object.is_null() {
            Ok(Self::default())
        } else {
            env.new_global_ref(object)
                .map(|reference| Self(Some(reference)))
        }
    }

    pub fn is_nil(&self) -> bool {
        self.0.is_none()
    }
    pub fn object(&self) -> &JObject<'static> {
        match &self.0 {
            Some(reference) => reference.as_obj(),
            None => &NIL,
        }
    }
}

pub struct Context<'a, 'vm> {
    pub env: &'a mut JNIEnv<'vm>,
    pub environment: Value,
    thread: Value,
    caller: Value,
}

impl<'a, 'vm> Context<'a, 'vm> {
    pub fn current(env: &'a mut JNIEnv<'vm>) -> Result<Self> {
        let (environment, thread, caller) = match handles(env) {
            Some(handles) => (
                Self::cached_static(env, handles, handles.environment)?,
                Self::cached_static(env, handles, handles.thread)?,
                Self::cached_static(env, handles, handles.caller)?,
            ),
            None => (
                Self::static_value(env, "env", "Lse/krka/kahlua/vm/KahluaTable;")?,
                Self::static_value(env, "thread", "Lse/krka/kahlua/vm/KahluaThread;")?,
                Self::static_value(env, "caller", "Lse/krka/kahlua/integration/LuaCaller;")?,
            ),
        };
        if environment.is_nil() || thread.is_nil() || caller.is_nil() {
            return Err("The game's Lua environment is unavailable".into());
        }
        Ok(Self {
            env,
            environment,
            thread,
            caller,
        })
    }

    fn cached_static(
        env: &mut JNIEnv<'vm>,
        handles: &Handles,
        field: JStaticFieldID,
    ) -> Result<Value> {
        // All three fields hold objects; the type selects only the JNI accessor.
        let object = env
            .get_static_field_unchecked(
                as_class(&handles.manager),
                field,
                JavaType::Object(String::new()),
            )
            .and_then(|v| v.l())
            .map_err(|e| e.to_string())?;
        Self::retain(env, &object)
    }

    fn static_value(env: &mut JNIEnv<'vm>, name: &str, signature: &str) -> Result<Value> {
        let object = env
            .get_static_field("zombie/Lua/LuaManager", name, signature)
            .and_then(|v| v.l())
            .map_err(|e| e.to_string())?;
        Self::retain(env, &object)
    }

    pub fn retain(env: &mut JNIEnv<'vm>, object: &JObject<'_>) -> Result<Value> {
        Value::retain(env, object).map_err(|e| e.to_string())
    }

    /// Runs JNI work in its own local frame. Every `Value` is a global
    /// reference, so whatever the work created locally is released when it
    /// returns, however long the surrounding native call lasts.
    pub fn jni<T>(
        &mut self,
        action: impl FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<T>,
    ) -> Result<T> {
        match self.env.with_local_frame(16, action) {
            Ok(value) => Ok(value),
            Err(error) => Err(failure(self.env, error)),
        }
    }

    pub fn string(&mut self, text: &str) -> Result<Value> {
        self.jni(|env| {
            let value = env.new_string(text)?;
            Value::retain(env, value)
        })
    }

    pub fn boolean(&mut self, value: bool) -> Result<Value> {
        // Boolean.valueOf returns these same two canonical objects.
        if let Some(handles) = handles(self.env) {
            let constant = if value { &handles.yes } else { &handles.no };
            return Ok(Value(Some(constant.clone())));
        }
        self.jni(|env| {
            let value = env
                .call_static_method(
                    "java/lang/Boolean",
                    "valueOf",
                    "(Z)Ljava/lang/Boolean;",
                    &[JValue::Bool(value.into())],
                )?
                .l()?;
            Value::retain(env, value)
        })
    }

    pub fn number(&mut self, value: f64) -> Result<Value> {
        if let Some(handles) = handles(self.env) {
            return self.jni(|env| {
                // SAFETY: double_of is Double.valueOf(D), resolved on the Double class.
                let value = unsafe {
                    env.call_static_method_unchecked(
                        as_class(&handles.double),
                        handles.double_of,
                        ReturnType::Object,
                        &[jvalue { d: value }],
                    )
                }?
                .l()?;
                Value::retain(env, value)
            });
        }
        self.jni(|env| {
            let value = env
                .call_static_method(
                    "java/lang/Double",
                    "valueOf",
                    "(D)Ljava/lang/Double;",
                    &[JValue::Double(value)],
                )?
                .l()?;
            Value::retain(env, value)
        })
    }

    pub fn table(&mut self) -> Result<Value> {
        self.jni(|env| {
            let map = env.new_object("java/util/LinkedHashMap", "()V", &[])?;
            let value = env.new_object(
                "se/krka/kahlua/j2se/KahluaTableImpl",
                "(Ljava/util/Map;)V",
                &[JValue::Object(&map)],
            )?;
            Value::retain(env, value)
        })
    }

    pub fn text(&mut self, value: &Value) -> Result<String> {
        if value.is_nil() {
            return Ok("nil".into());
        }
        self.jni(|env| {
            let object = env
                .call_method(value.object(), "toString", "()Ljava/lang/String;", &[])?
                .l()?;
            let text = env
                .get_string(&JString::from(object))?
                .to_string_lossy()
                .into_owned();
            Ok(text)
        })
    }

    pub fn truth(&mut self, value: &Value) -> Result<bool> {
        if value.is_nil() {
            return Ok(false);
        }
        if let Some(handles) = handles(self.env) {
            return self.jni(|env| {
                if !instance(env, value.object(), &handles.boolean) {
                    return Ok(true);
                }
                // SAFETY: The receiver is a non-null Boolean and the ID is Boolean.booleanValue()Z.
                unsafe {
                    env.call_method_unchecked(
                        value.object(),
                        handles.boolean_value,
                        ReturnType::Primitive(Primitive::Boolean),
                        &[],
                    )
                }?
                .z()
            });
        }
        self.jni(|env| {
            if env.is_instance_of(value.object(), "java/lang/Boolean")? {
                env.call_method(value.object(), "booleanValue", "()Z", &[])?
                    .z()
            } else {
                Ok(true)
            }
        })
    }

    pub fn numeric(&mut self, value: &Value) -> Result<f64> {
        let cached = handles(self.env);
        self.jni(|env| {
            if let Some(handles) = cached
                && instance(env, value.object(), &handles.number)
            {
                // SAFETY: The receiver is a non-null Number and the ID is Number.doubleValue()D.
                return unsafe {
                    env.call_method_unchecked(
                        value.object(),
                        handles.double_value,
                        ReturnType::Primitive(Primitive::Double),
                        &[],
                    )
                }?
                .d();
            }
            env.call_method(value.object(), "doubleValue", "()D", &[])?
                .d()
        })
    }

    pub fn java_trace(&mut self, cause: &Value) -> Result<String> {
        if cause.is_nil() {
            return Ok(String::new());
        }
        if !self.jni(|env| env.is_instance_of(cause.object(), "java/lang/Throwable"))? {
            return self.text(cause);
        }
        let text = self.jni(|env| {
            let writer = env.new_object("java/io/StringWriter", "()V", &[])?;
            let print = env.new_object(
                "java/io/PrintWriter",
                "(Ljava/io/Writer;)V",
                &[JValue::Object(&writer)],
            )?;
            env.call_method(
                cause.object(),
                "printStackTrace",
                "(Ljava/io/PrintWriter;)V",
                &[JValue::Object(&print)],
            )?;
            let text = env
                .call_method(writer, "toString", "()Ljava/lang/String;", &[])?
                .l()?;
            Value::retain(env, text)
        })?;
        self.text(&text)
    }

    pub fn same(&mut self, left: &Value, right: &Value) -> Result<bool> {
        self.jni(|env| env.is_same_object(left.object(), right.object()))
    }

    pub fn global(&mut self, name: &str) -> Result<Value> {
        let table = self.environment.clone();
        self.get(&table, name)
    }

    pub fn get(&mut self, table: &Value, name: &str) -> Result<Value> {
        if table.is_nil() {
            return Err(format!("Tried to read {name} of a missing Lua value"));
        }
        let cached = handles(self.env);
        self.jni(|env| {
            let key = env.new_string(name)?;
            if let Some(handles) = cached
                && instance(env, table.object(), &handles.table)
            {
                // SAFETY: The receiver implements KahluaTable, which declares rawget(Object)Object.
                let value = unsafe {
                    env.call_method_unchecked(
                        table.object(),
                        handles.rawget,
                        ReturnType::Object,
                        &[jvalue { l: key.as_raw() }],
                    )
                }?
                .l()?;
                return Value::retain(env, value);
            }
            let value = env
                .call_method(
                    table.object(),
                    "rawget",
                    "(Ljava/lang/Object;)Ljava/lang/Object;",
                    &[JValue::Object(&key)],
                )?
                .l()?;
            Value::retain(env, value)
        })
    }

    pub fn index(&mut self, table: &Value, name: &str) -> Result<Value> {
        let thread = self.thread.clone();
        let cached = handles(self.env);
        self.jni(|env| {
            let key = env.new_string(name)?;
            if let Some(handles) = cached
                && instance(env, thread.object(), &handles.kahlua_thread)
            {
                // SAFETY: thread is an instance of the KahluaThread class that
                // declares tableget(Object, Object)Object.
                let value = unsafe {
                    env.call_method_unchecked(
                        thread.object(),
                        handles.tableget,
                        ReturnType::Object,
                        &[
                            jvalue {
                                l: table.object().as_raw(),
                            },
                            jvalue { l: key.as_raw() },
                        ],
                    )
                }?
                .l()?;
                return Value::retain(env, value);
            }
            let value = env
                .call_method(
                    thread.object(),
                    "tableget",
                    "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                    &[JValue::Object(table.object()), JValue::Object(&key)],
                )?
                .l()?;
            Value::retain(env, value)
        })
    }

    pub fn set(&mut self, table: &Value, name: &str, value: &Value) -> Result<()> {
        let cached = handles(self.env);
        self.jni(|env| {
            let key = env.new_string(name)?;
            if let Some(handles) = cached
                && instance(env, table.object(), &handles.table)
            {
                // SAFETY: The receiver implements KahluaTable, which declares rawset(Object, Object)V.
                unsafe {
                    env.call_method_unchecked(
                        table.object(),
                        handles.rawset,
                        ReturnType::Primitive(Primitive::Void),
                        &[
                            jvalue { l: key.as_raw() },
                            jvalue {
                                l: value.object().as_raw(),
                            },
                        ],
                    )
                }?;
                return Ok(());
            }
            env.call_method(
                table.object(),
                "rawset",
                "(Ljava/lang/Object;Ljava/lang/Object;)V",
                &[JValue::Object(&key), JValue::Object(value.object())],
            )?;
            Ok(())
        })
    }

    pub fn entries(&mut self, table: &Value) -> Result<Vec<(Value, Value)>> {
        self.jni(|env| {
            let iterator = env
                .call_method(
                    table.object(),
                    "iterator",
                    "()Lse/krka/kahlua/vm/KahluaTableIterator;",
                    &[],
                )?
                .l()?;
            let mut result = Vec::new();
            while env.call_method(&iterator, "advance", "()Z", &[])?.z()? {
                let key = env
                    .call_method(&iterator, "getKey", "()Ljava/lang/Object;", &[])?
                    .l()?;
                let value = env
                    .call_method(&iterator, "getValue", "()Ljava/lang/Object;", &[])?
                    .l()?;
                let key = env.new_global_ref(key)?;
                let value = Value::retain(env, value)?;
                result.push((Value(Some(key)), value));
            }
            Ok(result)
        })
    }

    pub fn call(&mut self, callable: &Value, arguments: &[Value]) -> Result<Vec<Value>> {
        if callable.is_nil() {
            return Err("Attempted to call a missing host function".into());
        }
        let caller = self.caller.clone();
        let thread = self.thread.clone();
        let cached = handles(self.env);
        let result = self.jni(|env| {
            let args = match cached {
                Some(handles) => env.new_object_array(arguments.len() as i32, as_class(&handles.object), JObject::null())?,
                None => env.new_object_array(arguments.len() as i32, "java/lang/Object", JObject::null())?,
            };
            for (i, arg) in arguments.iter().enumerate() { env.set_object_array_element(&args, i as i32, arg.object())?; }
            let checked = cached.filter(|handles| {
                instance(env, caller.object(), &handles.lua_caller)
                    && instance(env, thread.object(), &handles.kahlua_thread)
            });
            let array = match checked {
                // SAFETY: caller is an instance of the LuaCaller class that declares
                // pcall(KahluaThread, Object, Object[])Object[]; thread is a KahluaThread.
                Some(handles) => unsafe { env.call_method_unchecked(caller.object(), handles.pcall, ReturnType::Array, &[jvalue { l: thread.object().as_raw() }, jvalue { l: callable.object().as_raw() }, jvalue { l: args.as_raw() }]) }?.l()?,
                None => env.call_method(caller.object(), "pcall", "(Lse/krka/kahlua/vm/KahluaThread;Ljava/lang/Object;[Ljava/lang/Object;)[Ljava/lang/Object;", &[JValue::Object(thread.object()), JValue::Object(callable.object()), JValue::Object(&args)])?.l()?,
            };
            let array = JObjectArray::from(array);
            let mut values = Vec::new();
            for i in 0..env.get_array_length(&array)? { let value = env.get_object_array_element(&array, i)?; values.push(Value::retain(env, value)?); }
            Ok(values)
        })?;
        if result.is_empty() || !self.truth(&result[0])? {
            let mut message = "Host Lua call failed".to_string();
            if let Some(error) = result.get(1) {
                message.push_str(&format!(": {}", self.text(error)?));
            }
            if let Some(trace) = result.get(2).filter(|trace| !trace.is_nil()) {
                message.push_str(&format!("\nLua traceback:\n{}", self.text(trace)?));
            }
            if let Some(cause) = result.get(3).filter(|cause| !cause.is_nil()) {
                message.push_str(&format!("\nJava traceback:\n{}", self.java_trace(cause)?));
            }
            return Err(message);
        }
        Ok(result.into_iter().skip(1).collect())
    }

    pub fn invoke(&mut self, receiver: &Value, name: &str, args: &[Value]) -> Result<Vec<Value>> {
        let function = self.index(receiver, name)?;
        let mut all = Vec::with_capacity(args.len() + 1);
        all.push(receiver.clone());
        all.extend_from_slice(args);
        self.call(&function, &all)
    }

    pub fn call_global(&mut self, name: &str, args: &[Value]) -> Result<Vec<Value>> {
        let function = self.global(name)?;
        self.call(&function, args)
    }

    pub fn compile(&mut self, text: &str, filename: &str) -> Result<Value> {
        let environment = self.environment.clone();
        self.jni(|env| {
            // Kahlua reads one character at a time. Buffer the same default-charset
            // decoder loadstring uses over the source's UTF-8 bytes.
            let bytes = env.byte_array_from_slice(text.as_bytes())?;
            let stream = env.new_object(
                "java/io/ByteArrayInputStream",
                "([B)V",
                &[JValue::Object(&bytes)],
            )?;
            let decoder = env.new_object(
                "java/io/InputStreamReader",
                "(Ljava/io/InputStream;)V",
                &[JValue::Object(&stream)],
            )?;
            let reader = env.new_object(
                "java/io/BufferedReader",
                "(Ljava/io/Reader;)V",
                &[JValue::Object(&decoder)],
            )?;
            let filename = env.new_string(filename)?;
            let closure = env
                .call_static_method(
                    "se/krka/kahlua/luaj/compiler/LuaCompiler",
                    "loadis",
                    "(Ljava/io/Reader;Ljava/lang/String;Lse/krka/kahlua/vm/KahluaTable;)Lse/krka/kahlua/vm/LuaClosure;",
                    &[JValue::Object(&reader), JValue::Object(&filename), JValue::Object(environment.object())],
                )?
                .l()?;
            let prototype = env
                .get_field(&closure, "prototype", "Lse/krka/kahlua/vm/Prototype;")?
                .l()?;
            source_metadata(env, &prototype, &filename)?;
            Value::retain(env, closure)
        })
    }

    pub fn frame_arguments(&mut self, frame: &JObject<'_>, count: i32) -> Result<Vec<Value>> {
        if !(0..=1024).contains(&count) {
            return Err("Invalid native Lua argument count".into());
        }
        let cached = handles(self.env);
        self.jni(|env| {
            let cached = cached.filter(|handles| instance(env, frame, &handles.frame));
            let mut args = Vec::new();
            for i in 0..count {
                let arg = match cached {
                    // SAFETY: The receiver is a non-null LuaCallFrame and the ID is its get(I)Object.
                    Some(handles) => unsafe {
                        env.call_method_unchecked(
                            frame,
                            handles.frame_get,
                            ReturnType::Object,
                            &[jvalue { i }],
                        )
                    }?,
                    None => {
                        env.call_method(frame, "get", "(I)Ljava/lang/Object;", &[JValue::Int(i)])?
                    }
                }
                .l()?;
                args.push(Value::retain(env, arg)?);
            }
            Ok(args)
        })
    }

    pub fn frame_return(&mut self, frame: &JObject<'_>, values: &[Value]) -> Result<i32> {
        let cached = handles(self.env);
        for value in values {
            self.jni(|env| {
                if let Some(handles) = cached
                    && instance(env, frame, &handles.frame)
                {
                    // SAFETY: The receiver is a non-null LuaCallFrame and the ID is its push(Object)I.
                    return unsafe {
                        env.call_method_unchecked(
                            frame,
                            handles.frame_push,
                            ReturnType::Primitive(Primitive::Int),
                            &[jvalue {
                                l: value.object().as_raw(),
                            }],
                        )
                    }
                    .map(drop);
                }
                env.call_method(
                    frame,
                    "push",
                    "(Ljava/lang/Object;)I",
                    &[JValue::Object(value.object())],
                )
                .map(drop)
            })?;
        }
        Ok(values.len() as i32)
    }
}

/// Names a compiled chunk and every function in it after its file, as the
/// game's own loader does, so tracebacks and callback owners name the file.
pub fn source_metadata(
    env: &mut JNIEnv<'_>,
    prototype: &JObject<'_>,
    filename: &JString<'_>,
) -> jni::errors::Result<()> {
    let path = env.get_string(filename)?.to_string_lossy().into_owned();
    let file = env.new_string(path.rsplit('/').next().unwrap_or(&path))?;
    let class = env.get_object_class(prototype)?;
    let fields = PrototypeFields {
        filename: env.get_field_id(&class, "filename", "Ljava/lang/String;")?,
        file: env.get_field_id(&class, "file", "Ljava/lang/String;")?,
        name: env.get_field_id(&class, "name", "Ljava/lang/String;")?,
        children: env.get_field_id(&class, "prototypes", "[Lse/krka/kahlua/vm/Prototype;")?,
    };
    fields.stamp(env, prototype, filename, &file)
}

struct PrototypeFields {
    filename: JFieldID,
    file: JFieldID,
    name: JFieldID,
    children: JFieldID,
}

impl PrototypeFields {
    fn stamp(
        &self,
        env: &mut JNIEnv<'_>,
        prototype: &JObject<'_>,
        filename: &JString<'_>,
        file: &JString<'_>,
    ) -> jni::errors::Result<()> {
        env.set_field_unchecked(prototype, self.filename, JValue::Object(filename))?;
        env.set_field_unchecked(prototype, self.file, JValue::Object(file))?;
        let name = env
            .get_field_unchecked(prototype, self.name, ReturnType::Object)?
            .l()?;
        let name = env.auto_local(name);
        if name.is_null() {
            env.set_field_unchecked(prototype, self.name, JValue::Object(filename))?;
        }
        let children = env
            .get_field_unchecked(prototype, self.children, ReturnType::Object)?
            .l()?;
        let children = env.auto_local(JObjectArray::from(children));
        if !children.is_null() {
            for index in 0..env.get_array_length(&*children)? {
                let child = env.get_object_array_element(&*children, index)?;
                let child = env.auto_local(child);
                self.stamp(env, &child, filename, file)?;
            }
        }
        Ok(())
    }
}
