//! The main menu after a server. Leaving a server, the game can build the menu
//! from that server's mod list instead of the player's own: it decides while it
//! still counts as connected. A mod that runs on the menu is then missing there
//! until the game restarts. A profile with `menu=true` (or its bundled template)
//! opts its mod in: on the first menu after a connected session, when that mod
//! is in the game's own mod list and available but not running, LuaBuddy has
//! the game reload the menu with the player's own list, as the game itself does
//! when the player backs out of a server's spawn screen. The menu that reload
//! produces never asks again, so a mod that still does not load cannot keep the
//! menu reloading. The game's other menu reloads (a new game's or a save's mod
//! list, the tutorial) are left alone: no server session came before them.

use crate::{
    activation, game, log,
    lua::{Context, Result},
    observe, profile_store, selections,
};
use jni::objects::JValue;
use luabuddy_core::{ModId, Profile};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicBool, Ordering},
};

/// A Lua environment ran connected to a server since the last menu check.
static CONNECTED: AtomicBool = AtomicBool::new(false);
/// A reload was asked for; the next Lua environment is its result.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the environment now starting is the reload asked for. Called first
/// as each environment starts, whatever it is, so the answer never outlives it.
pub fn take_asked() -> bool {
    ASKED.swap(false, Ordering::Relaxed)
}

/// Notes a session connected to a server: the next menu may hold its mods.
pub fn note_connected(context: &mut Context<'_, '_>) -> Result<()> {
    if game::client(context)? {
        CONNECTED.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Whether a profile opts in, itself or through its bundled template.
fn opted_in(profile: &Profile, templates: &[Profile]) -> bool {
    profile.enabled
        && (profile.menu
            || templates
                .iter()
                .any(|template| template.id == profile.id && template.menu))
}

/// The wanted mods that are not running on this menu and that the game would
/// load.
fn missing<'a>(
    wanted: &[&'a ModId],
    active: &BTreeSet<ModId>,
    mut available: impl FnMut(&ModId) -> bool,
) -> Vec<&'a ModId> {
    wanted
        .iter()
        .copied()
        .filter(|id| !active.contains(*id))
        .filter(|id| available(id))
        .collect()
}

/// On `OnMainMenuEnter`. The game fires it for the main menu while it still
/// counts the state it is leaving as current, so where the game says it is
/// cannot tell; and again for every menu reload, including the one joining a
/// server makes with that server's mods, which counts as connected.
/// `reloaded` says this menu is the reload LuaBuddy asked for.
pub fn entered(context: &mut Context<'_, '_>, reloaded: bool) -> Result<()> {
    if game::client(context)? {
        CONNECTED.store(true, Ordering::Relaxed);
        return Ok(());
    }
    let after_server = CONNECTED.swap(false, Ordering::Relaxed);
    if !after_server && !reloaded {
        return Ok(());
    }
    let profiles = selections::configured(context)?;
    let templates = profile_store::templates(context)?;
    let own = activation::selected_next_startup(context)?;
    let wanted = profiles
        .iter()
        .filter(|profile| own.contains(&profile.id) && opted_in(profile, &templates))
        .map(|profile| &profile.id)
        .collect::<Vec<_>>();
    if wanted.is_empty() {
        return Ok(());
    }
    let active = game::active(context)?;
    let mut failure = None;
    let missing = missing(&wanted, &active, |id| match available(context, id) {
        Ok(found) => found,
        Err(error) => {
            failure.get_or_insert(error);
            false
        }
    });
    if let Some(error) = failure {
        return Err(error);
    }
    let names = missing.iter().map(|id| id.as_str()).collect::<Vec<_>>();
    if reloaded {
        if names.is_empty() {
            let back = wanted.iter().map(|id| id.as_str()).collect::<Vec<_>>();
            log::info(
                "menu.restore",
                format!("{} run on the menu again", back.join(", ")),
            )
            .with(json!({ "restored": back }))
            .write();
        } else {
            log::warn(
                "menu.restore",
                format!(
                    "The menu was reloaded with your own mod list, but {} still did not load",
                    names.join(", ")
                ),
            )
            .with(json!({ "missing": names }))
            .write();
        }
        return Ok(());
    }
    if names.is_empty() {
        return Ok(());
    }
    // The game runs a delayed reload from the menu's own update, after it has
    // stopped counting as connected, so it reads the player's own list.
    context.jni(|env| {
        let core = env
            .call_static_method(
                "zombie/core/Core",
                "getInstance",
                "()Lzombie/core/Core;",
                &[],
            )?
            .l()?;
        let mods = env.new_string("default")?;
        let reason = env.new_string("exitJoinServer")?;
        env.call_method(
            &core,
            "DelayResetLua",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&mods), JValue::Object(&reason)],
        )?;
        Ok(())
    })?;
    ASKED.store(true, Ordering::Relaxed);
    log::info(
        "menu.restore",
        format!(
            "Reloading the menu with your own mod list so {} can run on it",
            names.join(", ")
        ),
    )
    .with(json!({ "missing": names, "world": observe::world(context) }))
    .write();
    Ok(())
}

/// Whether the game would load the mod: the test its own loader makes.
fn available(context: &mut Context<'_, '_>, id: &ModId) -> Result<bool> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(text: &str) -> Profile {
        Profile::parse("test.properties", text).unwrap()
    }

    #[test]
    fn a_profile_opts_in_itself_or_through_its_template_while_enabled() {
        let templates = [profile("id=Templated\nmenu=true\n")];
        assert!(opted_in(&profile("id=Own\nmenu=true\n"), &templates));
        assert!(opted_in(&profile("id=Templated\n"), &templates));
        assert!(!opted_in(&profile("id=Plain\n"), &templates));
        assert!(!opted_in(
            &profile("id=Templated\nenabled=false\n"),
            &templates
        ));
    }

    #[test]
    fn only_wanted_mods_that_are_absent_and_available_count() {
        let names = ["Menu", "Running", "Gone"]
            .map(|id| ModId::new(id).unwrap())
            .to_vec();
        let wanted = names.iter().collect::<Vec<_>>();
        let active = ["Running", "ServerMod"]
            .map(|id| ModId::new(id).unwrap())
            .into_iter()
            .collect::<BTreeSet<_>>();
        let found = missing(&wanted, &active, |id| id.as_str() != "Gone");
        assert_eq!(
            found.into_iter().map(ModId::as_str).collect::<Vec<_>>(),
            ["Menu"]
        );
    }
}
