use crate::lua::{Context, Result, Value};
use jni::objects::JValue;
use luabuddy_core::{ModId, NativeMetadata, Profile};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Whether this process is the dedicated server.
pub fn server(context: &mut Context<'_, '_>) -> Result<bool> {
    context.jni(|env| {
        env.get_static_field("zombie/network/GameServer", "server", "Z")?
            .z()
    })
}

/// Whether this process is a client connected to a server.
pub fn client(context: &mut Context<'_, '_>) -> Result<bool> {
    let connected = context.jni(|env| {
        env.get_static_field("zombie/network/GameClient", "client", "Z")?
            .z()
    })?;
    Ok(connected && !server(context)?)
}

pub fn property(context: &mut Context<'_, '_>, key: &str) -> Result<Option<String>> {
    let value = context.jni(|env| {
        let key = env.new_string(key)?;
        let value = env
            .call_static_method(
                "java/lang/System",
                "getProperty",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&key)],
            )?
            .l()?;
        Value::retain(env, value)
    })?;
    if value.is_nil() {
        Ok(None)
    } else {
        context.text(&value).map(Some)
    }
}

/// The game's cache folder, the root of everything LuaBuddy writes there.
pub fn cache_directory(context: &mut Context<'_, '_>) -> Result<std::path::PathBuf> {
    let filesystem = instance(context)?;
    let cache = object_method(context, &filesystem, "getCacheDir", "()Ljava/lang/String;")?;
    Ok(std::path::PathBuf::from(context.text(&cache)?))
}

pub fn instance(context: &mut Context<'_, '_>) -> Result<Value> {
    context.jni(|env| {
        let value = env
            .get_static_field(
                "zombie/ZomboidFileSystem",
                "instance",
                "Lzombie/ZomboidFileSystem;",
            )?
            .l()?;
        Value::retain(env, value)
    })
}

pub fn java_list(context: &mut Context<'_, '_>, list: &Value) -> Result<Vec<Value>> {
    if list.is_nil() {
        return Ok(Vec::new());
    }
    context.jni(|env| {
        let size = env.call_method(list.object(), "size", "()I", &[])?.i()?;
        let mut values = Vec::new();
        for i in 0..size {
            let value = env
                .call_method(
                    list.object(),
                    "get",
                    "(I)Ljava/lang/Object;",
                    &[JValue::Int(i)],
                )?
                .l()?;
            values.push(Value::retain(env, value)?);
        }
        Ok(values)
    })
}

pub fn active(context: &mut Context<'_, '_>) -> Result<BTreeSet<ModId>> {
    let filesystem = instance(context)?;
    let list = context.jni(|env| {
        let list = env
            .call_method(filesystem.object(), "getModIDs", "()Ljava/util/List;", &[])?
            .l()?;
        Value::retain(env, list)
    })?;
    let mut ids = BTreeSet::new();
    for value in java_list(context, &list)? {
        let id = context.text(&value)?;
        ids.extend(usable_id(id));
    }
    Ok(ids)
}

pub fn reset_discovery(context: &mut Context<'_, '_>) -> Result<()> {
    let filesystem = instance(context)?;
    context.jni(|env| {
        env.call_method(filesystem.object(), "resetModFolders", "()V", &[])?;
        env.call_static_method("zombie/gameStates/ChooseGameInfo", "Reset", "()V", &[])?;
        Ok(())
    })
}

fn object_method(
    context: &mut Context<'_, '_>,
    object: &Value,
    method: &str,
    signature: &str,
) -> Result<Value> {
    context.jni(|env| {
        let value = env
            .call_method(object.object(), method, signature, &[])?
            .l()?;
        Value::retain(env, value)
    })
}

/// The mods a mod's own metadata says it requires.
pub fn requirements(context: &mut Context<'_, '_>, info: &Value) -> Result<Vec<ModId>> {
    strings(context, info, "getRequire")
}

fn strings(context: &mut Context<'_, '_>, object: &Value, method: &str) -> Result<Vec<ModId>> {
    let list = object_method(context, object, method, "()Ljava/util/ArrayList;")?;
    let mut ids = Vec::new();
    for value in java_list(context, &list)? {
        let id = context.text(&value)?;
        ids.extend(usable_id(id));
    }
    Ok(ids)
}

/// A mod ID as LuaBuddy can name it. A blank metadata line arrives as an empty
/// entry; an ID no profile could hold names nothing LuaBuddy loads, so neither
/// stops the rest from being read.
fn usable_id(id: String) -> Option<ModId> {
    if id.trim().is_empty() {
        return None;
    }
    ModId::new(id.as_str())
        .inspect_err(|_| {
            // Read on every refresh, so each one is mentioned once.
            static SEEN: std::sync::Mutex<BTreeSet<String>> =
                std::sync::Mutex::new(BTreeSet::new());
            if SEEN.lock().is_ok_and(|mut seen| seen.insert(id.clone())) {
                eprintln!("[LuaBuddy] Ignoring a mod ID LuaBuddy can't name: {id:?}");
            }
        })
        .ok()
}

pub struct Discovered {
    pub metadata: BTreeMap<ModId, NativeMetadata>,
    pub infos: BTreeMap<ModId, Value>,
    pub failures: BTreeMap<ModId, String>,
}

/// Resolves the selected and native mods, registering Workshop folders with
/// the game so its own file lookups find them.
pub fn discover(
    context: &mut Context<'_, '_>,
    profiles: &[Profile],
    native: &BTreeSet<ModId>,
) -> Result<Discovered> {
    resolve(context, profiles, native, true)
}

/// Finds the same mods without registering Workshop folders or repairing their
/// layout, for work that runs before anything is loaded, such as warming the
/// disk cache. The game's own lookups still cache what they find, as they do
/// for its menus.
pub fn locate(
    context: &mut Context<'_, '_>,
    profiles: &[Profile],
    native: &BTreeSet<ModId>,
) -> Result<Discovered> {
    resolve(context, profiles, native, false)
}

fn resolve(
    context: &mut Context<'_, '_>,
    profiles: &[Profile],
    native: &BTreeSet<ModId>,
    register: bool,
) -> Result<Discovered> {
    let mut result = Discovered {
        metadata: BTreeMap::new(),
        infos: BTreeMap::new(),
        failures: BTreeMap::new(),
    };
    // Scanned once, the first time a profile needs it.
    let mut roots = None;
    for profile in profiles {
        if !profile.enabled && !native.contains(&profile.id) {
            continue;
        }
        let resolved = if profile.enabled {
            discover_one(context, profile, register, &mut roots)
        } else {
            native_info(context, &profile.id).and_then(|info| metadata(context, &profile.id, info))
        };
        match resolved {
            Ok((metadata, info)) => {
                result.metadata.insert(profile.id.clone(), metadata);
                result.infos.insert(profile.id.clone(), info);
            }
            Err(error) => {
                result.failures.insert(profile.id.clone(), error);
            }
        }
    }
    for id in native
        .iter()
        .filter(|id| !result.metadata.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>()
    {
        match native_info(context, &id).and_then(|info| metadata(context, &id, info)) {
            Ok((metadata, info)) => {
                result.metadata.insert(id.clone(), metadata);
                result.infos.insert(id, info);
            }
            Err(error) => {
                result.failures.entry(id).or_insert(error);
            }
        }
    }
    Ok(result)
}

/// Whether the game would load this mod: installed and available, as its own
/// mod loading checks.
pub fn available(context: &mut Context<'_, '_>, id: &ModId) -> Result<bool> {
    context.jni(|env| {
        let id = env.new_string(id.as_str())?;
        let value = env
            .call_static_method(
                "zombie/gameStates/ChooseGameInfo",
                "getAvailableModDetails",
                "(Ljava/lang/String;)Lzombie/gameStates/ChooseGameInfo$Mod;",
                &[JValue::Object(&id)],
            )?
            .l()?;
        Ok(!value.is_null())
    })
}

/// The game's record of an installed mod; nil when it isn't installed.
pub fn native_info(context: &mut Context<'_, '_>, id: &ModId) -> Result<Value> {
    context.jni(|env| {
        let id = env.new_string(id.as_str())?;
        let value = env
            .call_static_method(
                "zombie/gameStates/ChooseGameInfo",
                "getModDetails",
                "(Ljava/lang/String;)Lzombie/gameStates/ChooseGameInfo$Mod;",
                &[JValue::Object(&id)],
            )?
            .l()?;
        Value::retain(env, &value)
    })
}

fn read_mod_info(context: &mut Context<'_, '_>, root: &std::path::Path) -> Result<Value> {
    context.jni(|env| {
        let path = env.new_string(root.to_string_lossy())?;
        let value = env
            .call_static_method(
                "zombie/gameStates/ChooseGameInfo",
                "readModInfo",
                "(Ljava/lang/String;)Lzombie/gameStates/ChooseGameInfo$Mod;",
                &[JValue::Object(&path)],
            )?
            .l()?;
        Value::retain(env, &value)
    })
}

fn registered_workshop_info(context: &mut Context<'_, '_>, id: &ModId) -> Result<Value> {
    let filesystem = instance(context)?;
    let folders = context.jni(|env| {
        let name = env.new_string(id.as_str())?;
        let known = env
            .call_method(
                filesystem.object(),
                "getModDir",
                "(Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        let list = env.new_object("java/util/ArrayList", "()V", &[])?;
        env.call_method(
            filesystem.object(),
            "getAllModFolders",
            "(Ljava/util/List;)V",
            &[JValue::Object(&list)],
        )?;
        if !known.is_null() {
            env.call_method(
                &list,
                "add",
                "(ILjava/lang/Object;)V",
                &[JValue::Int(0), JValue::Object(&known)],
            )?;
        }
        Value::retain(env, &list)
    })?;
    for folder in java_list(context, &folders)? {
        let root = PathBuf::from(context.text(&folder)?);
        let info = read_mod_info(context, &root)?;
        if !info.is_nil() {
            let found = object_method(context, &info, "getId", "()Ljava/lang/String;")?;
            if context.text(&found)? == id.as_str() {
                return Ok(info);
            }
        }
    }
    Ok(Value::default())
}

fn discover_one(
    context: &mut Context<'_, '_>,
    profile: &Profile,
    register: bool,
    roots: &mut Option<Vec<PathBuf>>,
) -> Result<(NativeMetadata, Value)> {
    let mut info = if profile.path.is_some() {
        Value::default()
    } else if profile.workshop.is_some() {
        registered_workshop_info(context, &profile.id)?
    } else {
        native_info(context, &profile.id)?
    };
    let mut searched = false;
    if info.is_nil() {
        let root = if let Some(path) = &profile.path {
            Some(luabuddy_core::source::absolute_normalized_path(path).map_err(|e| e.to_string())?)
        } else if let Some(workshop_id) = profile.workshop {
            if !steam(context)? {
                return Err(format!(
                    "Steam is unavailable for Workshop item {workshop_id}; set path to its root directory."
                ));
            }
            let folder = context.jni(|env| {
                let workshop = env
                    .get_static_field(
                        "zombie/core/znet/SteamWorkshop",
                        "instance",
                        "Lzombie/core/znet/SteamWorkshop;",
                    )?
                    .l()?;
                let value = env
                    .call_method(
                        workshop,
                        "GetItemInstallFolder",
                        "(J)Ljava/lang/String;",
                        &[JValue::Long(workshop_id as i64)],
                    )?
                    .l()?;
                Value::retain(env, &value)
            })?;
            if folder.is_nil() {
                return Err(format!(
                    "Workshop item {workshop_id} is not available; install it through Steam or set path to its root directory."
                ));
            }
            Some(
                luabuddy_core::source::absolute_normalized_path(&PathBuf::from(
                    context.text(&folder)?,
                ))
                .map_err(|e| e.to_string())?,
            )
        } else {
            searched = true;
            info = search(context, &profile.id, register, roots)?;
            if info.is_nil() && !steam(context)? {
                return Err(format!(
                    "Mod not installed: {}. Steam is unavailable, so Workshop items were not searched; install it or set path to its mod directory.",
                    profile.id
                ));
            }
            None
        };
        if let Some(root) = root {
            if register && root.join("mod.info").is_file() {
                repair_flat_root(context, &root)?;
            }
            info = read_mod_info(context, &root)?;
        }
    }
    let resolved = metadata(context, &profile.id, info)?;
    // A mod found outside the game's own list, by any of the routes above, is
    // registered so the game's lookups by ID find it too.
    let unknown = register && profile.path.is_none() && {
        let filesystem = instance(context)?;
        let id = context.string(profile.id.as_str())?;
        context.jni(|env| {
            let dir = env
                .call_method(
                    filesystem.object(),
                    "getModDir",
                    "(Ljava/lang/String;)Ljava/lang/String;",
                    &[JValue::Object(id.object())],
                )?
                .l()?;
            Ok(dir.is_null())
        })?
    };
    if register && (profile.workshop.is_some() || searched || unknown) {
        let filesystem = instance(context)?;
        let dir = object_method(context, &resolved.1, "getDir", "()Ljava/lang/String;")?;
        context.jni(|env| {
            let id = env.new_string(profile.id.as_str())?;
            env.call_method(
                filesystem.object(),
                "setModIdToDir",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&id), JValue::Object(dir.object())],
            )?;
            // The game remembers an ID it could not find and answers every
            // later lookup from that, even after the mod is read.
            let missing = env
                .get_static_field(
                    "zombie/gameStates/ChooseGameInfo",
                    "MissingMods",
                    "Ljava/util/HashSet;",
                )?
                .l()?;
            env.call_method(
                missing,
                "remove",
                "(Ljava/lang/Object;)Z",
                &[JValue::Object(&id)],
            )?;
            Ok(())
        })?;
    }
    Ok(resolved)
}

/// The first folder outside the game's own list whose mod.info the game reads
/// as this ID. Only folders that declare it are repaired.
fn search(
    context: &mut Context<'_, '_>,
    id: &ModId,
    register: bool,
    roots: &mut Option<Vec<PathBuf>>,
) -> Result<Value> {
    let candidates = match roots {
        Some(roots) => roots.clone(),
        None => roots.insert(flat_roots(context)?).clone(),
    };
    for root in candidates {
        if declared_id(&root).as_deref() != Some(id.as_str()) {
            continue;
        }
        if register {
            repair_flat_root(context, &root)?;
        }
        let info = read_mod_info(context, &root)?;
        if !info.is_nil() {
            let found = object_method(context, &info, "getId", "()Ljava/lang/String;")?;
            if context.text(&found)? == id.as_str() {
                return Ok(info);
            }
        }
    }
    Ok(Value::default())
}

/// Folders with mod.info at their top level that the game's own list leaves
/// out, because it looks only in `common/` and version folders: the folders
/// inside each place the game keeps mods and the Workshop items themselves, in
/// the game's configured order.
pub fn flat_roots(context: &mut Context<'_, '_>) -> Result<Vec<PathBuf>> {
    let filesystem = instance(context)?;
    let listed = context.jni(|env| {
        let list = env.new_object("java/util/ArrayList", "()V", &[])?;
        env.call_method(
            filesystem.object(),
            "getAllModFolders",
            "(Ljava/util/List;)V",
            &[JValue::Object(&list)],
        )?;
        Value::retain(env, list)
    })?;
    let mut native = BTreeSet::new();
    for folder in java_list(context, &listed)? {
        native.insert(PathBuf::from(context.text(&folder)?));
    }
    // Listing them settles the game's order, `-modfolders` or its default.
    let order = context.jni(|env| {
        // A private field; without it the game's default order is used.
        let order = match env.get_field(filesystem.object(), "modFoldersOrder", "Ljava/util/List;")
        {
            Ok(order) => order.l()?,
            Err(_) => {
                env.exception_clear()?;
                jni::objects::JObject::null()
            }
        };
        Value::retain(env, order)
    })?;
    let mut categories = Vec::new();
    if order.is_nil() {
        categories.extend(["workshop", "steam", "mods"].map(String::from));
    } else {
        for category in java_list(context, &order)? {
            categories.push(context.text(&category)?);
        }
    }
    let mut roots = Vec::new();
    for category in categories {
        match category.as_str() {
            "workshop" => {
                for parent in parents(context, &filesystem, "getStagedItemModsFolders")? {
                    roots.extend(children(&parent));
                }
            }
            "steam" => {
                for parent in parents(context, &filesystem, "getInstalledItemModsFolders")? {
                    roots.extend(children(&parent));
                }
                roots.extend(workshop_items(context)?);
            }
            "mods" => {
                let local = context.jni(|env| {
                    let name = env.new_string("mods")?;
                    let local = env
                        .call_method(
                            filesystem.object(),
                            "getCacheDirSub",
                            "(Ljava/lang/String;)Ljava/lang/String;",
                            &[JValue::Object(&name)],
                        )?
                        .l()?;
                    Value::retain(env, local)
                })?;
                if !local.is_nil() {
                    roots.extend(children(&PathBuf::from(context.text(&local)?)));
                }
            }
            _ => (),
        }
    }
    // A Build 41 mod also keeps mod.info at its top, and its mod.info rarely
    // names a version, so only one that asks for Build 42 or later counts. The
    // game also skips its example mod.
    let mut seen = BTreeSet::new();
    roots.retain(|root| {
        let example = root
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("examplemod"));
        let build42 = declared(root, "versionMin=")
            .and_then(|version| version.split('.').next()?.parse::<u32>().ok())
            .is_some_and(|major| major >= 42);
        !example && build42 && !native.contains(root) && seen.insert(root.clone())
    });
    Ok(roots)
}

fn parents(
    context: &mut Context<'_, '_>,
    filesystem: &Value,
    method: &str,
) -> Result<Vec<PathBuf>> {
    let listed = context.jni(|env| {
        let list = env.new_object("java/util/ArrayList", "()V", &[])?;
        env.call_method(
            filesystem.object(),
            method,
            "(Ljava/util/List;)V",
            &[JValue::Object(&list)],
        )?;
        Value::retain(env, list)
    })?;
    let mut parents = Vec::new();
    for parent in java_list(context, &listed)? {
        parents.push(PathBuf::from(context.text(&parent)?));
    }
    Ok(parents)
}

fn children(parent: &std::path::Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

/// The installed Workshop items' own folders; none without Steam.
fn workshop_items(context: &mut Context<'_, '_>) -> Result<Vec<PathBuf>> {
    if !steam(context)? {
        return Ok(Vec::new());
    }
    context.jni(|env| {
        let workshop = env
            .get_static_field(
                "zombie/core/znet/SteamWorkshop",
                "instance",
                "Lzombie/core/znet/SteamWorkshop;",
            )?
            .l()?;
        let array = env
            .call_method(
                workshop,
                "GetInstalledItemFolders",
                "()[Ljava/lang/String;",
                &[],
            )?
            .l()?;
        if array.is_null() {
            return Ok(Vec::new());
        }
        let array = jni::objects::JObjectArray::from(array);
        let mut folders = Vec::new();
        for index in 0..env.get_array_length(&array)? {
            let folder = env.get_object_array_element(&array, index)?;
            if !folder.is_null() {
                let folder = env.auto_local(jni::objects::JString::from(folder));
                folders.push(PathBuf::from(String::from(env.get_string(&folder)?)));
            }
        }
        Ok(folders)
    })
}

fn steam(context: &mut Context<'_, '_>) -> Result<bool> {
    context.jni(|env| {
        env.call_static_method(
            "zombie/core/znet/SteamUtils",
            "isSteamModeEnabled",
            "()Z",
            &[],
        )?
        .z()
    })
}

/// The `id=` a folder's top-level mod.info declares, so a mod can be found
/// without repairing every folder it might be in. The game's parser still
/// confirms it.
pub(crate) fn declared_id(root: &std::path::Path) -> Option<String> {
    declared(root, "id=")
}

/// A key in a folder's top-level mod.info, read as the game reads it: a line
/// that starts with the key, the last such line winning, with undecodable
/// bytes replaced.
fn declared(root: &std::path::Path, key: &str) -> Option<String> {
    let bytes = std::fs::read(root.join("mod.info")).ok()?;
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|line| line.starts_with(key))
        .map(|line| line.replace(key, "").trim().to_owned())
        .next_back()
}

pub(crate) fn repair_flat_root(
    context: &mut Context<'_, '_>,
    root: &std::path::Path,
) -> Result<()> {
    let filesystem = instance(context)?;
    let flat = context.jni(|env| {
        let root = env.new_string(root.to_string_lossy())?;
        let flat = env
            .call_method(
                filesystem.object(),
                "getModInfoForDir",
                "(Ljava/lang/String;)Lzombie/gameStates/ChooseGameInfo$Mod;",
                &[JValue::Object(&root)],
            )?
            .l()?;
        Value::retain(env, &flat)
    })?;
    for method in ["getCommonDir", "getVersionDir"] {
        let dir = object_method(context, &flat, method, "()Ljava/lang/String;")?;
        if !dir.is_nil()
            && PathBuf::from(context.text(&dir)?)
                .join("mod.info")
                .is_file()
        {
            return Ok(());
        }
    }
    context.jni(|env| {
        let root_string = env.new_string(root.to_string_lossy())?;
        env.set_field(
            flat.object(),
            "commonDir",
            "Ljava/lang/String;",
            JValue::Object(&root_string),
        )?;
        env.set_field(
            flat.object(),
            "versionDir",
            "Ljava/lang/String;",
            JValue::Object(&root_string),
        )?;
        for (field, path) in [
            ("baseFile", root.to_owned()),
            ("mediaFile", root.join("media")),
        ] {
            let path = env.new_string(path.to_string_lossy())?;
            let file = env.new_object(
                "java/io/File",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&path)],
            )?;
            let folder = env
                .get_field(
                    flat.object(),
                    field,
                    "Lzombie/ZomboidFileSystem$PZModFolder;",
                )?
                .l()?;
            env.call_method(
                folder,
                "setWithCatch",
                "(Ljava/io/File;Ljava/io/File;)V",
                &[JValue::Object(&file), JValue::Object(&file)],
            )?;
        }
        // The game keeps the first reading of a folder, so one taken before
        // this repair, such as the read-ahead's, would still find no mod.info.
        env.set_field(flat.object(), "read", "Z", JValue::Bool(0))?;
        Ok(())
    })
}

fn metadata(
    context: &mut Context<'_, '_>,
    expected: &ModId,
    info: Value,
) -> Result<(NativeMetadata, Value)> {
    if info.is_nil() {
        return Err(format!(
            "Mod not installed: {expected}. Install it or set path to its mod directory."
        ));
    }
    let id = object_method(context, &info, "getId", "()Ljava/lang/String;")?;
    let id = ModId::new(context.text(&id)?).map_err(|e| e.to_string())?;
    if &id != expected {
        return Err(format!("Expected {expected} but found {id}"));
    }
    let available = context.jni(|env| {
        env.call_method(info.object(), "isAvailableSelf", "()Z", &[])?
            .z()
    })?;
    if !available {
        return Err(format!("Mod is unavailable for this game version: {id}"));
    }
    let mut roots = Vec::new();
    for method in ["getCommonDir", "getVersionDir"] {
        let root = object_method(context, &info, method, "()Ljava/lang/String;")?;
        if root.is_nil() {
            return Err(format!("Native mod metadata has no {method} root for {id}"));
        }
        let root = PathBuf::from(context.text(&root)?);
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let requires = strings(context, &info, "getRequire")?;
    let after = strings(context, &info, "getLoadAfter")?;
    let before = strings(context, &info, "getLoadBefore")?;
    Ok((
        NativeMetadata {
            id: Some(id),
            available,
            roots,
            requires,
            after,
            before,
        },
        info,
    ))
}

pub fn mount(context: &mut Context<'_, '_>, id: &ModId, info: &Value) -> Result<()> {
    let filesystem = instance(context)?;
    let root = object_method(context, info, "getDir", "()Ljava/lang/String;")?;
    context.jni(|env| {
        let id = env.new_string(id.as_str())?;
        env.call_method(
            filesystem.object(),
            "setModIdToDir",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&id), JValue::Object(root.object())],
        )?;
        env.call_method(
            filesystem.object(),
            "loadMod",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&id)],
        )?;
        Ok(())
    })
}

pub fn callbacks(
    context: &mut Context<'_, '_>,
    event: &str,
    filenames: &BTreeSet<String>,
) -> Result<Vec<Value>> {
    context.jni(|env| {
        let name = env.new_string(event)?;
        let event = env
            .call_static_method(
                "zombie/Lua/LuaEventManager",
                "AddEvent",
                "(Ljava/lang/String;)Lzombie/Lua/Event;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        let list = env
            .get_field(event, "callbacks", "Ljava/util/ArrayList;")?
            .l()?;
        let count = env.call_method(&list, "size", "()I", &[])?.i()?;
        let mut result = Vec::new();
        for index in 0..count {
            let callback = env
                .call_method(&list, "get", "(I)Ljava/lang/Object;", &[JValue::Int(index)])?
                .l()?;
            // Only a Lua closure comes from a script file; anything else that
            // was registered belongs to no mod and is left alone.
            if !env.is_instance_of(&callback, "se/krka/kahlua/vm/LuaClosure")? {
                continue;
            }
            let prototype = env
                .get_field(&callback, "prototype", "Lse/krka/kahlua/vm/Prototype;")?
                .l()?;
            let filename = env
                .get_field(prototype, "filename", "Ljava/lang/String;")?
                .l()?;
            if !filename.is_null() {
                let filename = String::from(env.get_string((&filename).into())?);
                if filenames.contains(&filename) {
                    result.push(Value(Some(env.new_global_ref(callback)?)));
                }
            }
        }
        Ok(result)
    })
}

pub fn callback_filename(context: &mut Context<'_, '_>, callback: &Value) -> Result<String> {
    let filename = context.jni(|env| {
        let prototype = env
            .get_field(
                callback.object(),
                "prototype",
                "Lse/krka/kahlua/vm/Prototype;",
            )?
            .l()?;
        let filename = env
            .get_field(prototype, "filename", "Ljava/lang/String;")?
            .l()?;
        Value::retain(env, &filename)
    })?;
    context.text(&filename)
}

pub fn callback_registered(
    context: &mut Context<'_, '_>,
    event: &str,
    callback: &Value,
) -> Result<bool> {
    callback_pending(context, event, callback, &[])
}

/// Remove deletes the first matching registration. If only some copies
/// survived, replay the corresponding suffix of the snapshot.
pub fn callback_pending(
    context: &mut Context<'_, '_>,
    event: &str,
    callback: &Value,
    later: &[Value],
) -> Result<bool> {
    context.jni(|env| {
        let name = env.new_string(event)?;
        let event = env
            .call_static_method(
                "zombie/Lua/LuaEventManager",
                "AddEvent",
                "(Ljava/lang/String;)Lzombie/Lua/Event;",
                &[JValue::Object(&name)],
            )?
            .l()?;
        let list = env
            .get_field(event, "callbacks", "Ljava/util/ArrayList;")?
            .l()?;
        let mut needed = 1;
        for other in later {
            if env.is_same_object(other.object(), callback.object())? {
                needed += 1;
            }
        }
        if needed > 1 {
            let count = env
                .call_static_method(
                    "java/util/Collections",
                    "frequency",
                    "(Ljava/util/Collection;Ljava/lang/Object;)I",
                    &[JValue::Object(&list), JValue::Object(callback.object())],
                )?
                .i()?;
            return Ok(count >= needed);
        }
        env.call_method(
            list,
            "contains",
            "(Ljava/lang/Object;)Z",
            &[JValue::Object(callback.object())],
        )?
        .z()
    })
}

pub fn remove_callbacks(
    context: &mut Context<'_, '_>,
    filenames: &BTreeSet<String>,
) -> Result<usize> {
    let events = context.jni(|env| {
        let list = env
            .get_static_field(
                "zombie/Lua/LuaEventManager",
                "EventList",
                "Ljava/util/ArrayList;",
            )?
            .l()?;
        Value::retain(env, &list)
    })?;
    let mut removed = 0;
    for event in java_list(context, &events)? {
        let name = context.jni(|env| {
            let name = env
                .get_field(event.object(), "name", "Ljava/lang/String;")?
                .l()?;
            Value::retain(env, &name)
        })?;
        let name = context.text(&name)?;
        let owned = callbacks(context, &name, filenames)?;
        if owned.is_empty() {
            continue;
        }
        let all = context.global("Events")?;
        let event = context.get(&all, &name)?;
        let remove = context.get(&event, "Remove")?;
        for callback in &owned {
            context.call(&remove, std::slice::from_ref(callback))?;
            removed += 1;
        }
        for callback in owned {
            if callback_registered(context, &name, &callback)? {
                return Err(format!(
                    "Native removal did not remove owned callback from {name}; reconnect before retrying"
                ));
            }
        }
    }
    Ok(removed)
}

/// Adds the mod's translations, returning how many entries it supplied.
pub fn translations(context: &mut Context<'_, '_>, roots: &[PathBuf]) -> Result<usize> {
    let prepared = context.jni(|env| read_translations(env, roots))?;
    add_translations(context, &prepared)?
        .ok_or_else(|| "The game's language changed while its translations were read".into())
}

/// A mod's translations, read and merged by the game's own parser but not yet
/// added to the game's tables, with the languages they were read for.
pub struct Translations {
    languages: Vec<jni::objects::GlobalRef>,
    sections: Vec<(jni::objects::GlobalRef, jni::objects::GlobalRef)>,
}

/// Reads the mod's translations with the game's parser. It touches nothing the
/// game reads, so it runs on any attached thread; adding them stays on the
/// game's thread, in the mod's own turn.
pub fn prepare_translations(env: &mut jni::JNIEnv<'_>, roots: &[PathBuf]) -> Result<Translations> {
    match env.with_local_frame(32, |env| read_translations(env, roots)) {
        Ok(prepared) => Ok(prepared),
        Err(error) => Err(crate::lua::failure(env, error)),
    }
}

/// The game's translation classes, resolved on the game's thread, where its
/// class loader is the one in use, for worker threads to read translations with.
static TRANSLATION_CLASSES: std::sync::OnceLock<Option<[jni::objects::GlobalRef; 2]>> =
    std::sync::OnceLock::new();

/// Whether translations can be read on other threads. Call it on the game's
/// thread before handing them work.
pub fn translation_classes(env: &mut jni::JNIEnv<'_>) -> bool {
    TRANSLATION_CLASSES
        .get_or_init(|| {
            let resolved = env
                .with_local_frame(4, |env| {
                    let translator = env.find_class("zombie/core/Translator")?;
                    let languages = env.find_class("zombie/core/Languages")?;
                    Ok::<_, jni::errors::Error>([
                        crate::lua::global(env, translator)?,
                        crate::lua::global(env, languages)?,
                    ])
                })
                .ok();
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            resolved
        })
        .is_some()
}

/// One of the game's translation classes: the one resolved on the game's
/// thread when there is one, otherwise looked up here.
fn translation_class<'local>(
    env: &mut jni::JNIEnv<'local>,
    index: usize,
) -> jni::errors::Result<jni::objects::JClass<'local>> {
    match TRANSLATION_CLASSES.get().and_then(Option::as_ref) {
        Some(classes) => Ok(env.new_local_ref(&classes[index])?.into()),
        None => env.find_class(["zombie/core/Translator", "zombie/core/Languages"][index]),
    }
}

/// The game's current language, the languages it falls back to in order, and
/// its default language, as the game's own translation loader walks them.
fn languages(env: &mut jni::JNIEnv<'_>) -> jni::errors::Result<Vec<jni::objects::GlobalRef>> {
    let translator = translation_class(env, 0)?;
    let manager_class = translation_class(env, 1)?;
    let mut languages: Vec<jni::objects::GlobalRef> = Vec::new();
    let mut language = env
        .call_static_method(&translator, "getLanguage", "()Lzombie/core/Language;", &[])?
        .l()?;
    let manager = env
        .get_static_field(&manager_class, "instance", "Lzombie/core/Languages;")?
        .l()?;
    while !language.is_null() && !same_as_any(env, &languages, &language)? {
        languages.push(crate::lua::global(env, &language)?);
        let base = env
            .call_method(&language, "base", "()Ljava/lang/String;", &[])?
            .l()?;
        language = env
            .call_method(
                &manager,
                "getByName",
                "(Ljava/lang/String;)Lzombie/core/Language;",
                &[JValue::Object(&base)],
            )?
            .l()?;
    }
    let fallback = env
        .call_static_method(
            &translator,
            "getDefaultLanguage",
            "()Lzombie/core/Language;",
            &[],
        )?
        .l()?;
    if !same_as_any(env, &languages, &fallback)? {
        languages.push(crate::lua::global(env, fallback)?);
    }
    Ok(languages)
}

fn read_translations(
    env: &mut jni::JNIEnv<'_>,
    roots: &[PathBuf],
) -> jni::errors::Result<Translations> {
    let languages = languages(env)?;
    let translator = translation_class(env, 0)?;
    let maps = env
        .get_static_field(&translator, "BY_NAME", "Ljava/util/Map;")?
        .l()?;
    let keys = env
        .call_method(&maps, "keySet", "()Ljava/util/Set;", &[])?
        .l()?;
    let keys = env
        .call_method(keys, "toArray", "()[Ljava/lang/Object;", &[])?
        .l()?;
    let keys = jni::objects::JObjectArray::from(keys);
    let identity = env
        .call_static_method(
            "java/util/function/Function",
            "identity",
            "()Ljava/util/function/Function;",
            &[],
        )?
        .l()?;
    let mut prepared = Vec::new();
    for index in 0..env.get_array_length(&keys)? {
        env.with_local_frame(16, |env| -> jni::errors::Result<()> {
            let section = env.get_object_array_element(&keys, index)?;
            let merged = env.new_object("java/util/LinkedHashMap", "()V", &[])?;
            for language in languages.iter().rev() {
                for root in roots {
                    env.with_local_frame(16, |env| -> jni::errors::Result<()> {
                        let root = env.new_string(root.to_string_lossy())?;
                        env.call_static_method(&translator, "tryFillMapFromFile", "(Ljava/lang/String;Ljava/lang/String;Ljava/util/Map;Lzombie/core/Language;Ljava/util/function/Function;)V", &[JValue::Object(&root), JValue::Object(&section), JValue::Object(&merged), JValue::Object(language.as_obj()), JValue::Object(&identity)])?;
                        Ok(())
                    })?;
                }
            }
            let entries = env.call_method(&merged, "entrySet", "()Ljava/util/Set;", &[])?.l()?;
            let iterator = env.call_method(entries, "iterator", "()Ljava/util/Iterator;", &[])?.l()?;
            while env.call_method(&iterator, "hasNext", "()Z", &[])?.z()? {
                env.with_local_frame(16, |env| -> jni::errors::Result<()> {
                    let entry = env.call_method(&iterator, "next", "()Ljava/lang/Object;", &[])?.l()?;
                    let value = env.call_method(&entry, "getValue", "()Ljava/lang/Object;", &[])?.l()?;
                    let value = env.call_static_method(&translator, "formatFixer", "(Ljava/lang/String;)Ljava/lang/String;", &[JValue::Object(&value)])?.l()?;
                    env.call_method(entry, "setValue", "(Ljava/lang/Object;)Ljava/lang/Object;", &[JValue::Object(&value)])?;
                    Ok(())
                })?;
            }
            prepared.push((crate::lua::global(env, section)?, crate::lua::global(env, merged)?));
            Ok(())
        })?;
    }
    Ok(Translations {
        languages,
        sections: prepared,
    })
}

/// Adds translations read earlier, returning how many entries they supplied,
/// or nothing when the game's languages have changed since they were read.
pub fn add_translations(
    context: &mut Context<'_, '_>,
    prepared: &Translations,
) -> Result<Option<usize>> {
    context.jni(|env| {
        let current = languages(env)?;
        if current.len() != prepared.languages.len() {
            return Ok(None);
        }
        for (now, then) in current.iter().zip(&prepared.languages) {
            if !env.is_same_object(now.as_obj(), then.as_obj())? {
                return Ok(None);
            }
        }
        let maps = env
            .get_static_field("zombie/core/Translator", "BY_NAME", "Ljava/util/Map;")?
            .l()?;
        let mut added = 0;
        for (section, merged) in &prepared.sections {
            added += env
                .call_method(merged.as_obj(), "size", "()I", &[])?
                .i()?
                .max(0) as usize;
            let target = env
                .call_method(
                    &maps,
                    "get",
                    "(Ljava/lang/Object;)Ljava/lang/Object;",
                    &[JValue::Object(section.as_obj())],
                )?
                .l()?;
            env.call_method(
                target,
                "putAll",
                "(Ljava/util/Map;)V",
                &[JValue::Object(merged.as_obj())],
            )?;
        }
        Ok(Some(added))
    })
}

fn same_as_any(
    env: &jni::JNIEnv<'_>,
    references: &[jni::objects::GlobalRef],
    object: &jni::objects::JObject<'_>,
) -> jni::errors::Result<bool> {
    for reference in references {
        if env.is_same_object(reference.as_obj(), object)? {
            return Ok(true);
        }
    }
    Ok(false)
}
