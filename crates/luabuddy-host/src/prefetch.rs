//! Reads, and compiles, selected mods' files ahead of loading them.
//!
//! Loading reads hundreds of small Lua files while the game waits. On a slow or
//! busy disk that takes far longer than everything else together, so the files
//! are read in the background as soon as the game's Lua starts: once for the
//! menu, and again while a joined world is loading. Compiling them takes most
//! of what remains, so while a joined world loads they are also compiled, and
//! the loader then only binds what it finds compiled for the exact same text.

use crate::{game, log, lua::Context, selections};
use luabuddy_core::property;
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::Instant,
};

/// The cache generation whose pass is running. A pass that outlives a release
/// of the cache, as one from an abandoned join does, must not stop the next
/// world from reading and compiling ahead.
static RUNNING: Mutex<Option<u64>> = Mutex::new(None);

/// Marks its generation's pass as finished, however the pass ends.
struct Pass(u64);

impl Drop for Pass {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        if *running == Some(self.0) {
            *running = None;
        }
    }
}

/// Failing to read ahead changes nothing but the time loading takes.
pub fn start(context: &mut Context<'_, '_>) {
    // Only a multiplayer client restores mods, so only its world compiles them.
    // Anywhere else, such as the menu, what was compiled is released, even while
    // a pass from an abandoned join is still running.
    let client = game::client(context).unwrap_or(false);
    if !client {
        crate::compile::clear();
    }
    let since = crate::compile::generation();
    let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    if *running == Some(since) {
        return;
    }
    *running = Some(since);
    drop(running);
    let pass = Pass(since);
    let mut profiles = match selections::configured(context) {
        Ok(profiles) => profiles,
        Err(error) => return log::debug("prefetch.skipped", error).write(),
    };
    profiles.retain(|profile| profile.enabled);
    if profiles.is_empty() {
        return;
    }
    let found = (|| {
        let active = game::active(context)?;
        profiles.retain(|profile| !active.contains(&profile.id));
        game::locate(context, &profiles, &Default::default()).map(|found| (found, active))
    })();
    let (found, active) = match found {
        Ok(found) => found,
        Err(error) => return log::debug("prefetch.skipped", error).write(),
    };
    let mut roots = found
        .metadata
        .values()
        .flat_map(|metadata| metadata.roots.iter().cloned())
        .collect::<Vec<_>>();
    roots.sort();
    roots.dedup();
    let compile = client
        .then(|| {
            let vm = context.env.get_java_vm().ok()?;
            crate::compile::available(context.env).then_some(vm)
        })
        .flatten()
        .map(|vm| {
            let mods = profiles
                .into_iter()
                .filter_map(|profile| {
                    let roots = found.metadata.get(&profile.id)?.roots.clone();
                    Some((profile, roots))
                })
                .collect::<Vec<_>>();
            let templates = game::property(context, property::TEMPLATES)
                .ok()
                .flatten()
                .map(PathBuf::from);
            (vm, mods, active, templates)
        });
    if roots.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("LuaBuddy prefetch".into())
        .spawn(move || {
            let _pass = pass;
            read_all(&roots, since);
            if let Some((vm, mods, active, templates)) = compile {
                let started = Instant::now();
                let threads = std::thread::available_parallelism()
                    .map_or(1, |count| usize::from(count) / 4)
                    .clamp(1, 4);
                let done = crate::runtime::precompile(
                    &vm,
                    &mods,
                    &active,
                    templates.as_deref(),
                    threads,
                    since,
                );
                log::debug(
                    "prefetch.compiled",
                    "Compiled the selected mods' files ahead of loading them",
                )
                .took(started.elapsed())
                .with(json!({
                    "compiled": done.compiled,
                    "compiledBefore": done.earlier,
                    "failed": done.failed,
                    "threads": threads,
                }))
                .write();
            }
        });
    if let Err(error) = spawned {
        log::debug("prefetch.skipped", error.to_string()).write();
    }
}

fn read_all(roots: &[PathBuf], since: u64) {
    let started = Instant::now();
    let (mut files, mut bytes) = (0_u64, 0_u64);
    for root in roots {
        // A join abandoned since this pass began needs none of the rest.
        if crate::compile::generation() != since {
            break;
        }
        read_tree(&root.join("media/lua"), 0, &mut files, &mut bytes);
    }
    log::debug(
        "prefetch.done",
        "Read the selected mods' files ahead of loading them",
    )
    .took(started.elapsed())
    .with(json!({ "roots": roots.len(), "files": files, "bytes": bytes }))
    .write();
}

fn read_tree(directory: &Path, depth: u32, files: &mut u64, bytes: &mut u64) {
    // Deeper than any real mod; a link cycle ends here.
    if depth > 16 {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = entry.file_name();
            if depth > 0
                || name.eq_ignore_ascii_case("shared")
                || name.eq_ignore_ascii_case("client")
            {
                read_tree(&path, depth + 1, files, bytes);
            }
        } else if depth > 0
            && path.is_file()
            && let Ok(mut file) = fs::File::open(&path)
            && let Ok(count) = std::io::copy(&mut file, &mut std::io::sink())
        {
            *files += 1;
            *bytes += count;
        }
    }
}
