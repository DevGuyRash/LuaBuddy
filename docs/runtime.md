# Runtime loading and profile reference

LuaBuddy restores selected shared and client Lua through Project Zomboid's existing compiler, Kahlua interpreter, mod discovery, translation parser, and file mounting APIs. First-party lifecycle and integration behavior is Rust. Third-party Workshop Lua remains managed host content.

## Activation and session ownership

The native JVM agent creates the management interface for a valid client menu environment. Live client/shared restoration remains a multiplayer-client operation. Dedicated servers retain normal native loading. Native server-loaded mods are skipped, and their declared ordering remains a constraint.

Initial restoration runs before the real `OnGameStart` dispatch. `install --early-ui` opts into restoration before `OnCreateUI`; `OnGameStart` remains a fallback. The early option applies to the selected batch and takes effect after a normal game restart. Hooks must tolerate player UI that does not exist yet.

Runtime commands remain unavailable until actual startup dispatch finishes. The adapter hooks the synchronous `Event.trigger` boundary, including owner-thread queued dispatch. A method entry/exit pair around the public queueing API would not establish that timing. An exceptional completion does not falsely mark startup ready.

The adapter retains the fingerprint-checked dispatcher body as a private method and registers the original `trigger` signature through the existing JNI bridge. Rust observes entry and normal return around the unchanged game method. Lifecycle observation installs no event breakpoints and reads no suspended frame locals. The original boolean result and pending game exception pass through the bridge. The class transform applies only to the initial definition in the system loader. A normal game restart is required to change this native bridge.

The Workshop download observer uses the same bridge. At the initial system-loader definition of `SteamWorkshop`, LuaBuddy checks the `onItemDownloaded` and `onItemNotDownloaded` bodies against their recorded fingerprints, keeps them as private methods, and registers the original signatures. Rust records the item and result, then runs the unchanged body once; its exceptions reach the game's caller. An unrecognized body leaves the class unchanged, and Workshop downloads are reported unavailable. Class load and prepare notifications stop once each bridge target is settled.

LuaBuddy requests JVM breakpoint support when the extension store holds an enabled approval as the JVM starts, or conservatively if JVMTI cannot read the store-location properties. Holding that support makes HotSpot compile the whole game less efficiently, and only approved [native extensions](evolution/extensions.md) use it. An extension approved while the game runs activates after the next normal restart; until then its diagnostics and **Retry waiting patches** say so. Another JVM agent that holds the breakpoints, such as a debugger, limits only native extensions.

Each Lua environment owns a session, one retained require resolver, module values, generation metadata, and callback ownership. Reconnect creates a fresh environment. A captured resolver from a retired environment is refused. Foreign-thread and reentrant operations are refused before mutation.

One-launch registrations have a separate process lifetime. On its first client environment initialization, including the menu, the native runtime validates the pending queue under an exclusive lock, then claims each usable registration by removing its file before third-party source execution, and retains those profiles across reconnects. A registration that is invalid or conflicts with a persistent profile stays in the queue without affecting the others, and files that are not registrations are ignored. A persistent profile that can't be read might shadow any registration, so the whole queue waits until that file is fixed or removed. A later process does not restore them, including after a crash or a launch that exits at the menu. A registration queued after initialization belongs to a future process. Persistent profiles and upstream source directories remain untouched. The CLI's `profiles` command lists unclaimed registrations separately from persistent profiles, reports the ones a claim would skip or hold, and names any profile file it can't read. See [one-launch testing](workflows.md#test-a-mod-for-one-game-launch).

## Click to Start

A mod can call `LuaBuddy.skipClickToStart(seconds)` to let the next single-player or multiplayer loading screen continue automatically. Each call opts in for one loading screen and returns `true` when accepted. With no argument or with `nil`, the request stays pending for 300 seconds. A finite number of seconds is clamped to 10–1800. A new request while one is pending renews its timeout, except as described for connection requests below. An invalid argument returns `false` and an error message.

For an automatic multiplayer reconnect, call `LuaBuddy.skipClickToStartForExistingPlayer(seconds)` when `OnConnectionStateChanged` reports `Connected`. This request applies to that connection only. It proceeds only when the game takes an existing character directly to its loading queue. Character creation retains its click prompt. A plain `skipClickToStart` request always covers the next loading screen: it drops a pending connection's character check, and a connection request made while a plain one is pending only renews its timeout. A connection request for a different connection replaces a pending connection request. A connection request also ends when its connection ends or changes; LuaBuddy then stops pressing for it and clears any click it set on that connection's loading screen.

The request survives Lua resets in the same game process. The game handles the click only once its own loading and readiness checks pass. The request ends when that loading screen leaves or the timeout elapses. Call `LuaBuddy.skipClickToStart(false)` to cancel a pending request. Cancellation returns `true` even if there is no request. The capability applies only to Click to Start. Errors and other prompts still require the game's normal handling.

## Profile fields

A profile is a UTF-8 Java-properties file with one native mod ID. LuaBuddy reads files ending in `.properties` directly in the profile directory, in filename order. Empty installations select no profiles. The Rust reader preserves Java escaping, continuations, and ASCII trimming semantics. Unknown keys, duplicate IDs, invalid booleans, cycles, and invalid metadata receive source-scoped errors.

| Field | Meaning |
| --- | --- |
| `id` | Exact native mod ID. |
| `enabled` | `true` by default. `false` prevents activation in a new session. It does not unload an existing generation. |
| `path` | Optional mod root relative to this profile's directory, or an absolute root. Native discovery remains the default. |
| `workshop` | Optional positive decimal Workshop item ID (up to 18 digits). An explicit `path` takes precedence. Otherwise LuaBuddy first checks registered mod folders for the mod ID, then asks Steam for the specified item's installation folder if no match was found. Without it, a mod the game does not list because its `mod.info` sits at the top of its folder, rather than in `common/` or a version folder, is found from its ID: LuaBuddy looks in every place the game keeps mods, in the game's order, and, when Steam is available, in the Workshop items themselves. Only a top-level `mod.info` that asks for Build 42 or later (`versionMin`) counts. |
| `item` | Optional positive decimal Workshop item ID (up to 18 digits) that publishes this mod. The in-game **Supported** tab, which lists bundled templates with an `item`, subscribes to it when the player chooses **Enable**. Unlike `workshop`, it never limits where the mod is found. |
| `name` | Optional name the **Supported** tab shows before the mod is installed; afterwards the game's own name is used. |
| `requires` | Additional required IDs. Native `require=` metadata still applies. |
| `before`, `after` | Optional coexistence order, combined with native metadata. These do not create requirements. |
| `exclude` | Semicolon-separated globs relative to `media/lua`. |
| `excludeWhen.ModID` | Additional exclusions while that ID is natively active. |
| `preload` | Native or registered modules required before this profile's sources execute. |
| `mount` | `false` by default. Opts into publishing common/version file paths through the native virtual filesystem. |
| `menu` | Unset by default, which takes the bundled template's value, else `false`. Declares that the mod runs on the main menu, so it is brought back there when the game builds the menu from a server's mod list. See [the main menu after a server](#the-main-menu-after-a-server). |
| `replay` | Opt-in `OnGameBoot`, `OnGameStart`, or `OnLoad` callbacks from this profile's restored source files. |
| `hook` | A supported compiled Rust integration identifier. The profile reader checks the identifier syntax. The runtime refuses a hook it does not have when preparing the mod. A hook's [patch file](#patch-files), when one ships, applies with it. |
| `patch` | Semicolon-separated [patch files](#patch-files) for this mod, relative to this profile's directory unless absolute. |
| `cleanup` | Bounded dotted path to an existing upstream callable, such as `Example.cleanup`. It is metadata, not evaluated source. |
| `live` | `auto`, `client-shared`, or `startup`. Controls whether source restoration is eligible or native startup is required. |

Every reader accepts a profile or template that is a regular file of at most 64 KiB, following a link to it; the `select` and `deselect` commands also refuse a symlinked file. A mod ID is nonempty and has no control characters. Selecting or deselecting a profile removes standalone `enabled` assignments and appends the requested value only if it is still needed, so repeated toggles do not grow the file.

List fields (`requires`, `before`, `after`, `preload`, `exclude`, `excludeWhen.ModID`, `replay`, and `patch`) use semicolons. Empty list entries are ignored. Boolean values must be lowercase `true` or `false`. A repeated property key in one file takes its last value.

Only the fields in this table and scoped `excludeWhen.ModID` keys are accepted. The obsolete `plugin` key is an unknown option, including an empty `plugin=` assignment. The runtime has no executable Lua-hook compatibility path. Use a supported compiled Rust `hook` or an explicitly enabled Rust extension.

For example, a cooperating upstream mod can declare its native cleanup function without supplying first-party executable Lua.

```properties
id=Example
replay=OnGameStart
cleanup=Example.cleanup
```

Bundled integration rules and Rust hook behavior remain under `profiles/`. Adding a bundled template does not enable it in an existing user configuration.

`live=auto` is conservative. Content with native definitions, maps, animation assets, texture packs, tile definitions, clothing, or server Lua requires normal startup. Sandbox settings alone are reported as a limitation. `live=client-shared` explicitly requests only the client/shared portion and reports the native components that remain outside LuaBuddy's activation. `live=startup` refuses late restoration. When neither the selected profile nor its bundled template sets `live`, LuaBuddy uses `auto`.

**Start with the game** and **Don't start with the game** edit the native default selection for the next ordinary loading path, with native dependency and dependent checks. They preserve the running world's selection and multiplayer server IDs. Restart confirmation uses the game's ordinary exit flow. Saving a future selection is distinct from activating the content in the current session.

## Source and require behavior

Native metadata selects common and version roots. Version files replace matching common files. The scanner reads shared and client Lua, excludes server Lua and shared translations, and recognizes case-insensitive Lua extensions. It reads upstream files in place without editing or vendoring them.

Dependencies and order are resolved before activation. All selected shared phases precede client phases. Each profile's post-load Rust hook completes before dependent client phases. Native preloads and scoped boot replay retain their defined positions.

Paths normalize slash, case, and the optional Lua extension. Shared and client scripts with the same module name remain distinct execution entries. Later ordered providers win logical-path collisions, while each owned source executes at most once in its generation. Shared aliases take precedence over client aliases. Unknown imports delegate to the game's captured original require function.

The first returned value is cached, including nil and false. Tables and closures keep object identity. Circular imports and failed modules do not retry in the same environment. Unrelated healthy profiles can continue, while a required profile's failure propagates to its dependents.

## Patch files

A patch file holds exact text edits to a mod's own source files. LuaBuddy's Rust patch engine reads it as data and makes the edits in memory after reading each file and before the game's compiler sees it. Files on disk stay as published. Patch files are not LuaBuddy's code: each belongs to one mod, may be written in that mod's language, and only changes the files of the mod whose profile applies it. A bundled one ships beside its profile template; LuaBuddy's Rust code never contains a patch's text.

A mod's patch files come from two places, applied in this order:

- **Its hook's patch file.** A bundled integration can ship `<hook>.patch` beside the profile templates. It applies whenever a profile names that `hook`, so existing profiles pick up a fix with no edit. Packaging, package verification and installation refuse a patch file that does not parse or that no template's `hook` names, and a template that names `patch=` itself.
- **The profile's own.** `patch=Fix.patch;More.patch` names files relative to the profile's directory. Use this for your own fixes to mods you run.

A patch file is UTF-8 text of at most 256 KiB. Outside an edit, a line is blank, a `#` comment, `file:` with a path below `media/lua` (as `exclude` names files) that starts a patch, or `reason:` describing it for the journal. A `file:` path starts with `client/` or `shared/` and ends with `.lua`, the only sources LuaBuddy loads. Each edit is a block of whole lines:

```text
file: client/Example/Tip.lua
reason: keeps the tip line inside its box
<<<<<<< find
    self:drawText(line, 6, self.height - room + 3,
=======
    self:drawText(line, 6, top or (self.height - room + 3),
>>>>>>> replace
```

The text between the markers matches an exact substring, which may start or end within a source line. Line endings are adapted: an edit written with plain newlines also fits a file that uses Windows line endings. One file may hold several `file:` patches, each with at least one edit.

Every edit must occur exactly once in its file, counting overlapping occurrences. If any edit matches nothing or more than once, or two edits overlap, that patch is skipped. Earlier successful patches to the same file remain in effect. The journal records a `mod.unpatched` warning naming the file, the patch file and the fix that is missing. A patch file that cannot be read or parsed is reported the same way, and so is a patched file that no longer compiles: LuaBuddy retries with the published file, dropping all edits to that file. An applied patch records `mod.patched`, and the mod's `mod.prepared` entry lists the patched files. A patch whose target the profile excludes is skipped silently; exclusions match patch paths ignoring case. `luabuddy profiles` reports patch files that cannot be read or parsed for enabled and queued profiles, the hook's included, from the installed templates and from the checked directory itself when it holds `<hook>.patch` files; whether an edit still matches is known only when the mod's real files load.

Patches apply only to sources LuaBuddy loads, the same scope as every other profile field. A mod the game loads natively, in single player or from a server's mod list, runs unpatched. Keep edits as small as the fix allows, anchored on lines specific enough to identify the code they change, and keep each file's line count so upstream error line numbers stay accurate. A missing or repeated anchor stops the patch; an anchor that still matches once after upstream changed the code around it still applies, so review a patch when its mod updates.

## Refresh and reload

**Load now** and **Load N waiting mods** validate the selected configuration, discover native metadata, and compile candidate sources before publishing mappings. Existing loaded generations, resolver identity, and cached values remain intact. Removing or disabling a running profile changes the next session's selection and does not claim an arbitrary unload.

A runtime addition cannot replace a running logical path or an effective import provider. It cannot require code to precede an already loaded native or local profile. Those cases require a compatible new connection or native startup.

Reload requires an enabled, locally loaded cooperating profile. The runtime captures the upstream cleanup callable and original activation context after successful activation. The context records the ID, original operation, runtime flag, shared session state, and activation IDs. A replacement does not substitute its context for the original generation's cleanup context.

The runtime prepares and compiles the replacement before cleanup. It refuses active dependents and any source filename shared by either the old or candidate generation with another running profile. It rejects a missing cleanup contract and unsupported native-loaded targets.

To refuse cleanup, return exactly `false` before changing anything. An optional second return value supplies the reason. Without one, LuaBuddy reports "Finish the current action first". The old generation and its diagnostic record remain intact. Returning exactly `true` permits replacement only after cleanup completed. An exception, nil, or another value makes cleanup uncertain. The generation is quarantined, further attempts are refused, and reconnect is required.

After accepted cleanup, LuaBuddy removes only callbacks from the old generation's uniquely owned upstream filenames through native event removal, once for every registration of a closure registered more than once. Removal is verified. Foreign callbacks remain intact. Profile/helper callbacks and external references require upstream cooperation. The loader cannot generally roll back arbitrary third-party globals, wrappers, actions, or other side effects.

## Scoped replay and assets

Only opted-in callbacks originating in restored upstream files are replayed. Profile/helper callbacks and foreign sources are excluded. Native registration order is preserved. Callbacks removed after a snapshot are skipped. Runtime startup replay occurs after the new batch's client phases and hooks, in `OnGameStart` then `OnLoad` order. Initial restoration uses the real events still ahead. A closure registered more than once is replayed once for each registration still present when its turn comes. During native `OnLoad` dispatch, the game visits newly appended listeners itself. Runtime additions therefore skip scoped `OnLoad` replay, and an error from one of those listeners goes to the game's own log rather than to its mod's status. A reload whose old generation has registered `OnLoad` listeners is refused until dispatch finishes, because removing those entries can move the game's iterator past an unrelated listener. The game iterates every event this way, so a reload started from inside another event's dispatch, such as a key or tick handler, can skip an unrelated listener of that event once; start a reload from the manager or after the dispatch instead.

Replay does not reproduce event arguments, previous world state, the entire startup lifecycle, or missing server code. Successful source initialization does not establish safe whole-mod reload.

Opt-in mounting exposes loose upstream files with native common/version precedence. It does not register every texture pack, map, animation set, item definition, sandbox page, or server component. It does not change the server's active mod IDs or checksum policy. The interface must distinguish eligible client/shared loading from required native startup, reconnect, or restart.

## The main menu after a server

Leaving a game, the game loads the menu's mods from the player's own list unless it still counts as connected to a server, in which case it loads that server's mod list. It still counts as connected when the connection is already gone as the player leaves, as when a server shuts down and the player chooses to exit to the main menu. A mod that runs on the menu, such as one that rejoins a server, is then missing there until the game restarts. A profile with `menu=true` opts its mod in; a profile without the key takes its bundled template's. When the menu opens with a server's mods and that mod is enabled in LuaBuddy, selected in the game's own mod list (**Start with the game**), available, and not running, LuaBuddy has the game reload the menu with the player's own list, using the same arguments as the game's own reload when the player backs out of a server's spawn screen. The game runs the reload from the menu's next update. The journal records the request as `menu.restore`.

The reload starts as no client, so it never asks again; if the mod still does not load, the journal says so on that menu. Only a menu whose mods were loaded while the game still counted as a client is considered. The menus a normal startup, a voluntary disconnect, or single-player reach, and the reloads for a new game, a continued save, the tutorial, or host settings, load their mods as no client and are left alone, as is the reload that joins a server, which runs as a client. A mod outside the game's own mod list is not brought back, because the menu loads only that list. A request the game has not run yet is withdrawn when another Lua environment starts first, or when a menu tick handler starts a join, so it cannot run out of turn later. A join started some other way within the menu's first frame can still meet it.

## Interface and diagnostics

The native Options controls preserve pending edits. Apply or discard those edits before profile mutation or loading. The manager uses the game's controls and owner-thread update callbacks. Repeated opening, dismissal, and no-op refresh preserve appropriate identity and focus. A new environment retires the old interface.

Each environment appends to `LuaBuddy/journal.jsonl` beneath the actual game cache, one JSON object per line, rotating to `journal.previous.jsonl` at 8 MiB. An intent and its steps on the same thread share an `operation` number. A nested loader operation gets its own number. The loader records what it decided and why, per-mod read, compile and run timings with thread CPU time (compile time on the game's thread and on worker threads separately), the files that ran slowly, the event callbacks and globals each mod added, translations and settings it restored, and player and open-container state before and after. Entries at info level and above also go to the game's log when the game logger is available, or to standard error otherwise. Starting the game with `-Dluabuddy.debug=true` echoes the detail entries too.

The environment also writes `LuaBuddy/diagnostics.json` beneath the actual game cache. Each report replaces the previous one whole, so a reader never sees a partial file; a worker flushes it to disk, falling back to the calling thread if worker creation fails. A flush error goes to standard error. On file systems that do not order a replacing rename after the file's data, a power loss shortly after a report can leave it empty or partial. Reports retain the session identity and actual running generations while recording the latest operation, timings, target, source, stage, native game/JVM versions, profile metadata, and available Lua/Java traces. A refused replacement records an operation error without replacing the old loaded record. A write failure is logged without stopping healthy profiles.

A mod that failed before any of its code ran, such as a syntax error, a missing requirement or an unreadable file, is retried by the next load in the same environment. One whose code ran and failed keeps its quarantined generation until reconnect. One unreadable profile file is reported on its own and does not stop the others. A mod that registers settings with the game's Mod Options gets its saved values restored as soon as its client code has run, after its optional `OnGameBoot` replay and before its profile hook and any late `OnGameStart` or `OnLoad` replay.

Selected mods' Lua files are read in the background when an environment's Lua starts, so that a join does not wait on a cold or busy disk. While a joined world loads, the same background work also reads and patches them as the loader will and compiles them with the game's own Lua compiler. When the mods load, the loader reads and patches them again, reuses each compilation made from exactly the same file name and text, compiles whatever differs, and reads each mod's translations on several threads; closures are still made, translations added and code run on the game's thread, in the order and at the points described above. A file edited in the meantime is simply compiled again, and a file keeps only its latest compilation. Compilations are released when the game returns to its menu, so a later join, a reconnect included, compiles again while its world loads. A pass still running for an abandoned join publishes nothing after that release and does not stop the next join's pass. During a connection, the game's Lua reset raises `OnMainMenuEnter` right after `OnGameBoot` while the game still counts as a client, and that event releases nothing: the game clears its client flag before the event of a real return to the menu. `mod.prepared` journal entries count the reused files. If the game lacks the compiler entry point or closure constructor LuaBuddy calls, the loader compiles on the game's thread as before; that compiling on other threads is safe was established from the 42.22.2 compiler and is not re-checked at run time. While the game's own event rewriting is switched on, which it leaves on after one of its own reloads fails to compile, the loader also compiles on the game's thread, in the order the game's loader uses. Translations read ahead are read again if a mod's preloads change the game's language.

Use `luabuddy diagnostics --cache-dir /path/to/cache` for the last report. The CLI checks the report format and completion state. Compare its session and timestamps with the launch you meant to inspect. `doctor` also warns if the report names a different profile directory from the installation. Neither command checks report age. Installed files alone do not establish runtime success.

### Journal events and timing fields

Each entry has `time` (UTC), `seq`, `session`, `level`, `event` and `message`. It can also have `operation`, `mod`, `durationMs` (elapsed wall time) and event-specific `data`. Use these exact event names when filtering the JSON lines:

| What to trace | Events |
| --- | --- |
| Agent initialization, callback errors and world readiness | `agent.started`, `agent.limited`, `agent.startup`, `agent.lifecycle`, `lifecycle.failed`, `session.started`, `session.ready` |
| Restoring the player's mods on a menu built from a server's list | `menu.restore` |
| Opt-in Click to Start requests | `click-to-start.requested`, `click-to-start.confirmed`, `click-to-start.finished`, `click-to-start.expired`, `click-to-start.cancelled`, `click-to-start.failed` |
| Profile and catalog reading, one-launch claims | `profile.template`, `profile.templates`, `profile.unreadable`, `catalog.unreadable`, `catalog.eligibility`, `selection.once` |
| Reading and compiling ahead | `prefetch.done`, `prefetch.compiled`, `prefetch.skipped` |
| Loader operation and ordering | `loader.intent`, `loader.resolved`, `loader.outcome`, `loader.failed` |
| Mod preparation, phases and results | `mod.stage`, `mod.prepared`, `mod.needs-game-start`, `mod.patched`, `mod.unpatched`, `mod.shared`, `mod.client`, `mod.replay`, `mod.loaded`, `mod.failed` |
| Hook observations, deferred work and cleanup | `mod.unexpected`, `favorites.restored`, `mod.deferred`, `mod.cleanup`, `mod.callbacks-removed`, `reload.summary` |
| Manager, Options and player actions | `ui.entry`, `ui.install`, `ui.opened`, `ui.closed`, `ui.sound`, `ui.failed`, `options.rebuilt`, `ui.action.intent`, `ui.action.outcome`, `ui.action.failed`, `selection.saved`, `startup.saved`, `enable.finished` |
| Workshop availability, queries and delivery | `workshop.downloads`, `workshop.unavailable`, `workshop.search`, `workshop.results`, `workshop.read`, `workshop.supported`, `workshop.subscribed`, `workshop.downloaded`, `workshop.delivery` |
| Extension startup/status and diagnostic failures | `extensions.start`, `extensions.publish`, `extensions.status`, `journal.unavailable`, `diagnostics.begin`, `diagnostics.write` |

In `mod.prepared`, `data.timingsMs` records `assess` (live eligibility), `scan` (source scanning and patching), `compile` (foreground compilation or binding interval) and `compileOffThread` (summed per-file worker compilation intervals). `data.reused` counts reused compilations. Worker intervals can overlap. `data.cpuMs` measures the calling thread during foreground preparation or the whole loader operation in its outcome or failure entry. It is null when thread CPU time is unavailable.

In `mod.shared` and `mod.client`, `data.timingsMs` records the steps reached: `preload`, `translations`, `mount`, `shared`, `client`, `replay` (boot callbacks), `options` and `hook`. `data.slowFiles` maps source names to elapsed milliseconds for calls taking at least 20 ms. The diagnostics report uses `startedAt`, `completedAt` and `durationMs` for the operation and `mods[ID].timingsMs` for per-mod steps.
