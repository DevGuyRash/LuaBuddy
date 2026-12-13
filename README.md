# LuaBuddy

LuaBuddy is an in-game mod manager for Project Zomboid Build 42. It can load eligible client/shared Lua into a multiplayer client, manage mods for the next normal startup, and show which mods actually loaded. Its loader and JVM patch engine are written in Rust. It runs upstream Lua using the game's own JVM and Kahlua interpreter; players do not need another loader, interpreter, or compiler.

A fresh install enables **no mods**. Install the upstream mods you want separately. A Workshop subscription delivers files; it does not activate LuaBuddy or select any of its optional mod profiles.

## Which download do I need?

| Platform | Where to get it | What has been verified |
| --- | --- | --- |
| Native Linux x86_64 (glibc 2.34+) | [Steam Workshop](https://steamcommunity.com/sharedfiles/filedetails/?id=3838682402) or the [v0.1.0-rc.16 GitHub prerelease](https://github.com/DevGuyRash/LuaBuddy/releases/tag/v0.1.0-rc.16) | Native game launch and in-game flows on Build 42.22.2 with earlier packages; rc.16 passed the native game/JVM proofs. [Compatibility and test scope](docs/compatibility.md). |
| Native Windows x64 | [Experimental command-line package from GitHub Actions](docs/windows-cli.md), not the Workshop archive or rc.16 release | Installation, rollback, and DLL startup in a test directory with a stock JDK, plus install and update on a real Windows 11 game installation. In-game Workshop delivery uses the same Steam ABI as Linux with Windows packing; it has not run a live account action on Windows. |
| macOS or Proton | No supported game package | No verified game execution. |

On Linux, close the game, extract the whole archive and double-click `luabuddy` in the extracted folder. Choose **Install / update**, then start the game normally through Steam. [Graphical setup and removal](workshop/Contents/mods/LuaBuddy_SetupGuide/SETUP.md) use an existing Zenity or KDialog utility; without one, use the command line below. To apply a native update, repeat setup from the new archive. Unsubscribing alone does not uninstall the runtime.

## Build and install

These commands build a Linux source checkout. If you already extracted a Linux package, open a terminal in its folder and run `./luabuddy verify-package`, then `./luabuddy install`. See the [installer reference](docs/evolution/install.md) for custom locations and maintenance.

If `test -x ./luabuddy` fails after extraction, extract the whole archive again using an archive manager and a filesystem that preserve Linux executable permissions. `verify-package` checks contents and native architecture, not the extracted launcher's executable permissions.

Build with the pinned Rust toolchain and lockfile, then create an integrity-checked package. Do not copy proprietary game files into a package.

```sh
cargo build --release --locked
target/release/luabuddy package --runtime target/release/libluabuddy_host.so --profiles-dir profiles --out dist/LuaBuddy-linux-x86_64
target/release/luabuddy verify-package --package dist/LuaBuddy-linux-x86_64
dist/LuaBuddy-linux-x86_64/luabuddy install --package dist/LuaBuddy-linux-x86_64 --game-dir /path/to/ProjectZomboid
```

Close the game before setup, then relaunch through Steam. Installation writes a reversible `ProjectZomboid64.site.json` override and leaves Steam's base launcher JSON intact. Setup does not stop or restart a running game. A running JVM keeps its current library until exit. See [installation, repair, rollback, and uninstall](docs/evolution/install.md).

The installer keeps the package's profile templates separate from your active configuration. Reinstalling does not overwrite personal profiles. To select specific integrations from an extracted package:

```sh
./luabuddy install --mod AllInfo --mod AutoAll
```

Use `--game-dir` or `PZ_GAME_DIR` when Steam discovery does not identify one installation; `luabuddy discover` lists the candidates. `luabuddy discover`, `verify`, `doctor`, and `diagnostics` return JSON. File verification establishes installation integrity; the runtime report and actual game checks establish whether loading succeeded.

## Manage mods in the game

Choose **LUABUDDY** in the game's main menu or pause menu, or **Open LuaBuddy** under **Options > Mods**. The menu line shows a count only when selected mods could not load.

**My mods** groups every installed mod by what it needs from you: **Needs attention**, **Running**, **Loads when you join a server** (or **On, not loaded yet** while connected), **Next launch**, and **Off**. Mods the game or server already loaded and folders it can't read are folded away until opened. Select a mod to see why it is in its state and what resolves it. The button under its details is the one action that fits that mod where you are, such as **Turn on** in the menu, **Load now** on a server, **Try again** after a failure that ran no code, or **Reload** for a mod with a cleanup contract. Right-click a mod, or choose **More...**, for every other action that applies to it. Actions that don't apply aren't offered.

Turning a mod on also turns on the mods it needs. Turning off a mod that others need offers to turn those off with it. **Start with the game** changes the game's own mod list for the next launch, which mods with maps, scripts or other startup-only content need. **Supported** lists bundled templates that declare a Workshop `item`, installed or not. Choose one you don't have and press **Enable**: LuaBuddy subscribes to it and the Workshop items its page says it needs, downloads them, then turns it on, and loads it at once when you are on a server. Steam keeps it updated from then on. Keep the window open, or open it again, until it finishes. Without Steam, **Enable** becomes **Open its page**. **Workshop** browses subscriptions or the whole Workshop through the game's Steam client and downloads items; it appears only when Steam is available. **Activity** shows what LuaBuddy did, newest first, with every step of an action when you search. **Tools** holds rescanning, native extensions when you have any, and the log folder. See [common tasks](docs/workflows.md).

LuaBuddy records each action as an intent, its steps and its outcome in `LuaBuddy/journal.jsonl` beneath the game cache, with timings and the surrounding player and world state. Notable entries also appear in the game's own `console.txt`. `diagnostics.json` beside it describes the state the last operation left.

Turning a mod off does not unload code that is already running; that ends when you reconnect. [Runtime behavior](docs/runtime.md) defines native-startup, missing-server-code, ordering, reload, and lifecycle limits.

Local mods use the game's native discovery or an explicit `path=` root. A Build 42 mod whose `mod.info` sits at the top of its folder, which the game itself skips, is found from its ID alone. The CLI can save a generic local selection with `select --mod ID --path ROOT`. Add `--once` to queue it for one game process, including reconnects. LuaBuddy consumes only its temporary registration and leaves source directories and normal profiles intact. `deselect` disables a future selection, while `deselect --once` cancels an unclaimed registration. See [the full testing workflow](docs/workflows.md#test-a-mod-for-one-game-launch).

## Select optional integrations

The table lists the templates in this source checkout. The published **v0.1.0-rc.16 Linux archive** and the current Workshop package contain all 28 templates listed here; the rc.3 archive lacked **Auto Share Map Markers**, **PourIntoContainer**, **Shelf Aware!**, and **Second Nature**. Check an extracted package's `profiles/` directory to see what it includes. Unlisted mods can still be selected by native ID, but a profile without a template has no exclusions or other compatibility settings.

Install the upstream content and choose only the integrations you want. Native dependency metadata remains authoritative. Select additional dependency profiles only when the server or native loader does not already supply them.

| Workshop mod | `--mod` ID | Integration |
| --- | --- | --- |
| [AllTheInfo](https://steamcommunity.com/sharedfiles/filedetails/?id=3781129962) | `AllInfo` | Restore settings and runtime moodles, retain its opt-in SelfTest, and attach its custom Options tab when added during play. |
| [Auto All](https://steamcommunity.com/sharedfiles/filedetails/?id=3777237134) | `AutoAll` | Native mechanics preloads, initialization check, and scoped runtime startup initialization. |
| [Easy Pickings](https://steamcommunity.com/sharedfiles/filedetails/?id=3788245131) | `WalkLootForage` | Restore the saved forage key and loot priority. |
| [LootSense: Storage](https://steamcommunity.com/sharedfiles/filedetails/?id=3733326180) | `LootSenseStorage` | Restore its display settings. |
| [LootSense: QuickStack](https://steamcommunity.com/sharedfiles/filedetails/?id=3733862305) | `LootSenseQuickStack` | Restore settings; discover optional Storage dynamically, including when it is added later. |
| [Craft Planner](https://steamcommunity.com/sharedfiles/filedetails/?id=3808092704) | `CraftPlanner` | Mount UI images, run its missed Neat Crafting initialization, restore settings and an already tracked window. |
| [NeatUI Inventory](https://steamcommunity.com/sharedfiles/filedetails/?id=3820447422) | `NeatUI_Inventory` | Requires `NeatUI_Framework`; mount images, rebuild existing pages through upstream code, restore native/NeatUI layouts, preserve current runtime geometry and pane preferences, and load before the bundled inventory/tooltip wrappers. |
| [Better Context Menu Icons](https://steamcommunity.com/sharedfiles/filedetails/?id=3830018449) | `SuperOl3gContextMenuIcons` | Mount images and register after Auto All and Alarm Syndrome when selected. |
| [What It Does](https://steamcommunity.com/sharedfiles/filedetails/?id=3823732502) | `WhatItDoes` | Uses upstream client Lua without a custom hook. |
| [Alarm Syndrome](https://steamcommunity.com/sharedfiles/filedetails/?id=3409527910) | `P4AlarmSyndrome` | Mount alarm icons, run its missed `OnLoad` initialization, and restore settings. |
| [ReloadAllAmmo](https://steamcommunity.com/sharedfiles/filedetails/?id=3774932027) | `ReloadAllAmmo` | Mount radial icons; use upstream client Lua and native optional Gunworks ordering without a custom hook. |
| [Auto Fishing](https://steamcommunity.com/sharedfiles/filedetails/?id=3804080377) | `AutoFishing` | Mount its UI image; use upstream fishing actions and sandbox-value fallbacks without a custom hook. |
| [Easy Drop'n'Loot](https://steamcommunity.com/sharedfiles/filedetails/?id=2871469707) | `KADropnLoot` | Restore its saved settings; wrap NeatUI Inventory when selected so upstream inventory buttons and category-transfer menus remain available. |
| [Area Tasks](https://steamcommunity.com/sharedfiles/filedetails/?id=3793163745) | `AreaTasks` | Uses upstream initialization, native tasks, and multiplayer sandbox-value fallbacks without a custom hook. |
| [Loot Tracker](https://steamcommunity.com/sharedfiles/filedetails/?id=3823828778) | `LootTrackerB42` | Mount map icons, restore saved preferences, and use upstream map tracking, local multiplayer saves, and the vanilla respawn-wave countdown. |
| [Auto Share Map Markers](https://steamcommunity.com/sharedfiles/filedetails/?id=3796750635) | `AutoShareMapMarkers` | New multiplayer map symbols and notes default to **Everyone**. The upstream mod remembers your last visibility choice. |
| [PourIntoContainer](https://steamcommunity.com/sharedfiles/filedetails/?id=3735378533) | `PourIntoContainer` | Restores the upstream inventory menu but omits its options module so vanilla liquid controls stay available in a fresh session. Its custom Pour/Empty actions are not supplied to a server; use **Fluid > Transfer Liquid** or **Fluid > Empty** on a server without them. |
| [Shelf Aware!](https://steamcommunity.com/sharedfiles/filedetails/?id=3775396697) | `PinyosShelfAware` | Reference window plus its automatic tracking of what you carry, what is in registered base storage, and where you saw titles. The scanner stays on the client; it does not upload records to the server. Its loot helpers (ownership badges, a tooltip line, and taking only the titles you lack) load after NeatUI Inventory when that is selected; its patch file keeps the tooltip line clear of AllTheInfo's rows when both load at startup or on a new connection (Shelf Aware! added during play after AllTheInfo still overlaps until you reconnect); NeatUI's grid view hides the badges, its list view shows them. Excludes death recovery. Records are not a durable local save. |
| [True Line of Sight](https://steamcommunity.com/sharedfiles/filedetails/?id=3792740760) | `TrueLineOfSight` | Mount its fallback outline image and restore saved preferences; use upstream player and render callbacks without startup replay. |
| [Batch Craft Recipe](https://steamcommunity.com/sharedfiles/filedetails/?id=3584890848) | `vac_mod_b42_10` | Use upstream right-click batch modes, native crafting actions, and craft-recipe tag changes without a custom hook. |
| [Nutrition Helper UI](https://steamcommunity.com/sharedfiles/filedetails/?id=3803702351) | `NutritionHelper` | Restore saved preferences and attach the Health-tab button; load before AllTheInfo when both are selected so both food-tooltip renderers remain available. |
| [Quick Build Menu](https://steamcommunity.com/sharedfiles/filedetails/?id=3741839491) | `QuickBuildMenu` | Preload the native build action, restore saved options, and preserve handcraft favorites during upstream startup cleanup. |
| [NeatUI Mechanics](https://steamcommunity.com/sharedfiles/filedetails/?id=3832114824) | `NeatUI_Mechanics` | Requires `NeatUI_Framework`; mount images, restore preferences, and use upstream setup for existing mechanics windows and sidebars while preserving current window dimensions. |
| [Better Crafting](https://steamcommunity.com/sharedfiles/filedetails/?id=3618123324) | `EURY_CRAFTING` | Restore and apply saved preferences; use upstream recipe browsing, XP tooltips, sorting, ingredient memory, and favorites. |
| [Banger's Retro Car Dashboard](https://steamcommunity.com/sharedfiles/filedetails/?id=3739256322) | `RetroDashboard` | Mount its images and use the upstream dashboard factory for existing player UI when loading during play. |
| [Mod Manager Reforged (Client)](https://steamcommunity.com/sharedfiles/filedetails/?id=3737874810) | `MMReforgedC` | Mount images and run its missed boot patch registration. Enable it normally in the game's Mods menu for the main-menu manager. |
| [Second Nature](https://steamcommunity.com/sharedfiles/filedetails/?id=3847462147) | `SecondNature` | Mount its menu icons and use upstream client Lua without a custom hook. A runtime addition replays its startup, which installs the right-click entry, the moodle and food-tooltip hooks and resumes a remembered Autopilot. Yoga and Meditation need Lifestyle: Hobbies from the server or native loading. |
| [NeatUI Framework](https://steamcommunity.com/sharedfiles/filedetails/?id=3508537032) | `NeatUI_Framework` | Optional dependency profile for NeatUI Inventory and Mechanics; mount the framework's UI images. |

For PourIntoContainer and Shelf Aware!, [select the complete templates](docs/workflows.md#pour-and-shelf-aware-on-a-multiplayer-client), not an ID-only profile.

Existing profiles and settings survive adding another selection. Auto All and AllTheInfo remain independent optional integrations. The integration code lives in `profiles/hooks.rs`; generic loader and patcher code does not select a default mod set.

Late client loading cannot register every native asset, execute missing server code, or reconstruct earlier world state. Auto Fishing's custom animation and sandbox-page setup require normal loading. Alarm Syndrome's server-synchronized custom action needs its server component. Better Crafting's server fixes are not supplied by its client profile. Mod Manager Reforged's own initial-menu integration requires normal native activation. LuaBuddy's manager edits LuaBuddy selections rather than replacing that mod's presets.

Declared order also applies to already running mods. Nutrition Helper must precede AllTheInfo. NeatUI Inventory must precede the wrappers named by its profile. An incompatible runtime addition is refused before mutation. Use a compatible new connection or normal native loading.

Upstream gameplay limitations remain upstream. File mounting does not register maps, item definitions, animation sets, or every texture cache. The profiles preserve the game's active server list and do not bypass checksums or server authority.

## Configure a profile

Use the exact native `id=` from the mod's `mod.info`. A mod without a bundled template starts with a declarative ID-only profile.

```properties
id=Example
```

Profiles support native-root discovery or an explicit `path`, dependency and optional ordering metadata, source exclusions, preloads, scoped replay, opt-in mounting, explicit live-loading policy, Rust hook identifiers, and a bounded upstream cleanup path. See the [profile and lifecycle reference](docs/runtime.md).

Custom first-party integration logic belongs in a compiled Rust hook or an explicitly enabled Rust extension. Fixes to a mod's own source go in a separate [patch file](docs/runtime.md#patch-files) that belongs to that mod, never in LuaBuddy's code: a bundled integration ships `<hook>.patch` beside its template, and your profile can name your own with `patch=`. LuaBuddy's Rust engine applies exact edits in memory and skips a patch when its edits no longer match. The installer does not translate old Lua hook files or import their configuration.

## Develop patches and extensions

The reusable Rust registry provides exact targets and fingerprints, ownership, deterministic priority and dependencies, explicit capability negotiation, receipt-based installation, conflict diagnostics, and scoped disable. The JVM backend currently supports entry observation, integer argument changes, and integer-like replacement. It rejects unsupported after, around, reference-replacement, and result-edit operations.

Compiled Rust extensions use a versioned C ABI. Loading requires exact artifact, provenance, privilege, install, and enable approval. A downloaded Workshop library has no automatic native execution permission. Native extensions have the process's OS privileges. Read the [Rust patcher API and ABI](docs/evolution/patcher.md) and [JVM backend contract](docs/evolution/jvm-patcher.md).

## Verify a checkout

Run the portable aggregate without proprietary game files, or supply a supported installed game for native proofs.

```sh
cargo xtask check --portable --offline
cargo xtask check --offline --game-dir /path/to/ProjectZomboid
cargo xtask check --offline --audit --game-dir /path/to/ProjectZomboid
```

An offline build needs the locked dependencies already cached. The optional offline audit also needs a cached advisory database. [Verification](docs/verification.md) describes fetching those development inputs, evidence, exact proof scope, and separate graphical and performance gates. The [migration verification report](docs/evolution/verification-report.md) and [behavior ledger](docs/evolution/behavior.md) record earlier artifact-specific results; the [original migration request](docs/evolution/request.md) describes goals rather than shipped features. The [rc.3 event-dispatch benchmark](docs/evolution/event-dispatch.md) covers a headless workload, not game FPS. [Publishing](docs/publishing.md) covers the release and Workshop listing. The [design records index](docs/evolution/README.md) lists every record and evidence file.
