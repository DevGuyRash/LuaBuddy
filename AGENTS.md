# LuaBuddy

LuaBuddy provides a Rust-native mod manager, reusable patch engine, and late client/shared Lua loader for Project Zomboid. Bundled mod profiles are optional integrations, not the product's default mod list. A fresh installation selects no mods unless the user supplies `--mod` or creates profiles.

## Keep the core small

- Implement first-party runtime, installer, patch, profile, and interface behavior in Rust, including generated code and executable resources. Use the game's existing JVM and Kahlua facilities to run upstream content.
- Never wrap another language in Rust to satisfy this rule. LuaBuddy code must not embed, generate, or carry Lua, Java, JavaScript, or other non-Rust source in string literals, constants, build scripts, macros, or bundled resources, nor run such source as its own behavior. The only non-Rust text LuaBuddy ships is mod patch files, described next. Tests and proofs may hold another language's text only as fixtures that exercise LuaBuddy, never as shipped behavior.
- Keep mod source patches out of LuaBuddy. A patch belongs to one mod and its hook, not to LuaBuddy's code: it lives in its own `.patch` file beside that mod's profile template (`profiles/<hook>.patch`, shipped with the template) or in a user's profile directory, it may contain that mod's language, and it changes only the files of the mod whose profile applies it. LuaBuddy's Rust patch engine reads and applies patch files as data; Rust code never contains their contents.
- Reuse LuaBuddy's native patch engine and Project Zomboid's mod discovery, version selection, dependency metadata, file mounting, translations, and game behavior. Do not build parallel game frameworks or copy upstream implementations.
- Keep mod IDs, compatibility rules, and mod-specific initialization in `profiles/`. Keep the Rust core, game adapter, and installer independent of particular mods and default selections.
- Start with an `id=` profile. Trace the native lifecycle before adding ordering, preloads, mounting, event replay, exclusions, a Rust hook, or a mod patch file. Patch upstream source only to repair a defect no hook, wrapper, or setting can reach, with the smallest exact edit. Require upstream source or a reproduced failure to demonstrate the need; prefer configuration and normal upstream initialization to custom repairs.
- Add a core capability only when an integration needs it and it can serve arbitrary user mods. Make behavior that changes the game environment opt-in and document its limits.
- Read upstream Workshop files in place. Do not vendor mods, edit their files, pin version directories, duplicate their settings, or reimplement their features. Ordinary upstream source updates should need no LuaBuddy change; a mod patch edits text only in memory, stops applying when its anchor changes, and is reviewed again when its mod updates.
- Follow existing idioms and use the smallest complete change. Avoid speculative abstractions, new dependencies, and maintenance work without a current requirement.

## Keep integrations independent

- Support each optional mod on its own, with its actual required dependencies, and alongside other selected mods. Do not assume the bundled profiles are all enabled or that users have only bundled mods.
- Use native dependency metadata first. Use `requires` for real requirements and `before`/`after` for optional coexistence; do not turn an optional companion into a required dependency.
- Preserve AutoAll and AllTheInfo features when adding integrations. Prefer upstream hooks and composable wrappers. Do not disable their features to accommodate another mod or disable another mod's features when the conflicting mod is absent.
- Keep exceptions in the integration that needs them. Avoid broad exclusions, global event triggering, or replacing shared game functions when a narrower upstream mechanism works.
- Treat initial restoration, runtime addition, and cooperative reload as distinct lifecycles. Hooks must tolerate the objects available at each stage. Use native events still ahead; opt into scoped replay only for missed initialization. Successful loading does not establish safe reload; follow the cleanup contract in [runtime loading](docs/runtime.md).
- Adapt existing UI through upstream factories and native layout APIs. Preserve live geometry, pin state, visibility, and preferences when rebuilding controls.
- Preserve user profiles and settings. Adding a bundled profile does not authorize enabling it in a user's existing configuration.
- Distinguish loader defects from upstream gameplay limitations and keep diagnostics truthful. Client code cannot provide missing server code, replay the whole startup lifecycle, or register every kind of asset after startup; document these limits instead of masking failures or recreating features.

## Verify the result

Build the whole change before writing tests. Exercise the user-facing behavior first, then add integration or unit tests only for gaps the earlier checks do not cover. Derive expected results from the request, native APIs, or upstream behavior rather than the implementation under test.

Run `cargo xtask check --offline --audit --game-dir /path/to/ProjectZomboid` when the game, locked dependencies, and advisory cache are available; otherwise run the portable checks documented in `docs/verification.md` and name the unavailable checks. Integration changes need checks with each affected mod alone and relevant combinations, including AutoAll and AllTheInfo. Cover initial restoration and reconnect, plus runtime addition and repeated no-op refresh where supported; exercise actual controls and saved preferences, not just successful initialization. Use disposable profiles, caches, displays, and servers for game checks; leave the user's running game untouched and keep personal paths, logs, saves, and downloaded dependencies out of Git. Report the exact verification scope without claiming every mod combination works.

Frontend code, including UI compatibility hooks, must be written and reviewed by a Claude model, with a GPT review in parallel as a supplement.
