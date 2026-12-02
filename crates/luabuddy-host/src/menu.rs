//! The main menu after a server. Leaving a game the game loads the menu's mods
//! with `loadMods("default")`, which reads the server's mod list instead of the
//! player's own while the game still counts as a client. That happens when the
//! connection is already gone as the player leaves, as when a server shuts down
//! and the player chooses to exit to the main menu. A mod that runs on the menu
//! is then missing there until the game restarts. A profile with `menu=true`
//! opts its mod in: when that mod is in the game's own mod list but not running
//! on such a menu, LuaBuddy has the game reload the menu with the player's own
//! list, with the arguments the game itself uses when the player backs out of
//! a server's spawn screen. That reload starts as no client, so it never asks
//! again; its menu reports a mod it still did not bring.

use crate::{
    activation, game, log,
    lua::{Context, Result},
    observe, profile_store, selections,
};
use jni::{
    JNIEnv,
    objects::{JObject, JString, JValue},
};
use luabuddy_core::{ModId, Profile};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
};

/// The Lua environment starting now loaded its mods while still a client.
static FROM_SERVER: AtomicBool = AtomicBool::new(false);
/// A reload was requested; the next menu reports whether it brought the mods.
static REQUESTED: AtomicBool = AtomicBool::new(false);
/// The requested reload has not run yet.
static PENDING: AtomicBool = AtomicBool::new(false);

const MODS: &str = "default";
const REASON: &str = "exitJoinServer";

/// Whether a requested reload still waits for the menu's next update.
pub fn pending() -> bool {
    PENDING.load(Ordering::Relaxed)
}

/// Withdraw the requested reload if the game still holds it. The game keeps
/// one delayed reload and clears it only when it runs it, so a request that a
/// join or another environment overtook would otherwise run later, out of turn.
fn withdraw(context: &mut Context<'_, '_>) -> Result<()> {
    if !PENDING.load(Ordering::Relaxed) {
        return Ok(());
    }
    // Cleared only once the slot has been read, so a failure retries later.
    context.jni(|env| {
        let core = core(env)?;
        let held = |env: &mut JNIEnv<'_>, field: &str| -> jni::errors::Result<Option<String>> {
            let value = env.get_field(&core, field, "Ljava/lang/String;")?.l()?;
            if value.is_null() {
                return Ok(None);
            }
            Ok(Some(env.get_string(&JString::from(value))?.into()))
        };
        let ours = held(env, "delayResetLuaActiveMods")?.as_deref() == Some(MODS)
            && held(env, "delayResetLuaReason")?.as_deref() == Some(REASON);
        if ours {
            // Withdrawn before it ran, so no later menu is its result.
            REQUESTED.store(false, Ordering::Relaxed);
            env.call_method(
                &core,
                "DelayResetLua",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[
                    JValue::Object(&JObject::null()),
                    JValue::Object(&JObject::null()),
                ],
            )?;
        }
        Ok(())
    })?;
    PENDING.store(false, Ordering::Relaxed);
    Ok(())
}

fn core<'local>(env: &mut JNIEnv<'local>) -> jni::errors::Result<JObject<'local>> {
    env.call_static_method(
        "zombie/core/Core",
        "getInstance",
        "()Lzombie/core/Core;",
        &[],
    )?
    .l()
}

/// After a menu frame's `OnFETick` while a reload waits: a join a tick handler
/// started makes the game a client, and the reload would then load the
/// server's mods into the join, so it is withdrawn. The game dispatches the
/// event only when some Lua registered a handler for it, which a mod joining
/// from the menu's tick has.
pub fn frame(context: &mut Context<'_, '_>) {
    if game::client(context).unwrap_or(false)
        && let Err(error) = withdraw(context)
    {
        log::warn(
            "menu.restore",
            format!("Could not withdraw the menu reload: {error}"),
        )
        .write();
    }
}

/// On `OnGameBoot`, which every Lua environment fires once after loading its
/// mods: record whether they were loaded as a client.
pub fn booted(context: &mut Context<'_, '_>) {
    // The requested reload has run, or another environment overtook it.
    if let Err(error) = withdraw(context) {
        log::warn(
            "menu.restore",
            format!("Could not withdraw the menu reload: {error}"),
        )
        .write();
    }
    let client = game::client(context).unwrap_or(false);
    FROM_SERVER.store(client, Ordering::Relaxed);
}

/// The opted-in mods that belong on this menu and are not running on it: in
/// the player's own list, available, and not active. A profile without the
/// key takes its template's.
fn missing(
    profiles: &[Profile],
    templates: &[Profile],
    own: &BTreeSet<ModId>,
    active: &BTreeSet<ModId>,
    mut available: impl FnMut(&ModId) -> Result<bool>,
) -> Result<Vec<ModId>> {
    let mut found = Vec::new();
    for profile in profiles.iter().filter(|profile| profile.enabled) {
        let menu = profile
            .menu
            .or_else(|| {
                templates
                    .iter()
                    .find(|template| template.id == profile.id)
                    .and_then(|template| template.menu)
            })
            .unwrap_or(false);
        if menu
            && own.contains(&profile.id)
            && !active.contains(&profile.id)
            && available(&profile.id)?
        {
            found.push(profile.id.clone());
        }
    }
    Ok(found)
}

/// On `OnMainMenuEnter`: reload the menu with the player's own mod list when
/// its mods came from a server and an opted-in mod is missing, and on the menu
/// that reload produces, report a mod it still did not bring. Joining a server
/// fires the event too, still as a client, and is left alone.
pub fn entered(context: &mut Context<'_, '_>) -> Result<()> {
    let from_server = FROM_SERVER.swap(false, Ordering::Relaxed);
    if game::client(context)? {
        return Ok(());
    }
    let requested = REQUESTED.swap(false, Ordering::Relaxed);
    if !from_server && !requested {
        return Ok(());
    }
    let profiles = selections::configured(context)?;
    if !profiles.iter().any(|profile| profile.enabled) {
        return Ok(());
    }
    let templates = profile_store::templates(context)?;
    let own = activation::selected_next_startup(context)?;
    let active = game::active(context)?;
    let missing = missing(&profiles, &templates, &own, &active, |id| {
        game::available(context, id)
    })?;
    let names = missing.iter().map(ModId::as_str).collect::<Vec<_>>();
    if !from_server {
        // The menu the requested reload produced.
        if !names.is_empty() {
            log::warn(
                "menu.restore",
                format!(
                    "After the requested reload, {} still does not run on the menu",
                    names.join(", ")
                ),
            )
            .with(json!({ "missing": names }))
            .write();
        }
        return Ok(());
    }
    if missing.is_empty() {
        return Ok(());
    }
    // The game runs a delayed reload from the menu's next update; this menu no
    // longer counts as a client, so it reads the player's own list.
    context.jni(|env| {
        let core = core(env)?;
        let mods = env.new_string(MODS)?;
        let reason = env.new_string(REASON)?;
        env.call_method(
            &core,
            "DelayResetLua",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&mods), JValue::Object(&reason)],
        )?;
        Ok(())
    })?;
    PENDING.store(true, Ordering::Relaxed);
    REQUESTED.store(true, Ordering::Relaxed);
    log::info(
        "menu.restore",
        format!(
            "The menu loaded the server's mods; requested a reload with your own so {} can run",
            names.join(", ")
        ),
    )
    .with(json!({ "missing": names, "world": observe::world(context) }))
    .write();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(text: &str) -> Profile {
        Profile::parse("test.properties", text).unwrap()
    }

    fn ids(list: &[&str]) -> BTreeSet<ModId> {
        list.iter().map(|id| ModId::new(*id).unwrap()).collect()
    }

    #[test]
    fn opted_in_mods_of_the_players_own_list_that_are_absent_count() {
        let profiles = [
            profile("id=Menu\nmenu=true\n"),
            profile("id=Running\nmenu=true\n"),
            profile("id=NotOwn\nmenu=true\n"),
            profile("id=Plain\n"),
            profile("id=Off\nmenu=true\nenabled=false\n"),
            profile("id=Gone\nmenu=true\n"),
            profile("id=Inherits\n"),
            profile("id=Declines\nmenu=false\n"),
        ];
        let templates = [
            profile("id=Inherits\nmenu=true\n"),
            profile("id=Declines\nmenu=true\n"),
            profile("id=Plain\n"),
        ];
        let own = ids(&[
            "Menu", "Running", "Plain", "Off", "Gone", "Inherits", "Declines",
        ]);
        let active = ids(&["Running", "ServerMod"]);
        let found = missing(&profiles, &templates, &own, &active, |id| {
            Ok(id.as_str() != "Gone")
        })
        .unwrap();
        assert_eq!(
            found,
            vec![ModId::new("Menu").unwrap(), ModId::new("Inherits").unwrap()]
        );
    }
}
