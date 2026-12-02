# Native performance evidence

Performance acceptance remains open. Five alternating baseline/enabled pairs completed against the fixed [acceptance budget](performance-budget.md), but timing and resident-memory differences were smaller than the observed run spread. A separate lifecycle workload completed all 28 cycles and collected all 46 scoped retired objects. Reconnect resident growth exceeded the investigation threshold. A native-only control reproduced substantial growth with the LuaBuddy runtime absent. These results establish no budget pass or precise incremental loader cost.

The measured product image is optimized Linux x86_64 runtime SHA256 `832d2d869d648a5bd304e03831df6eca4ce78543301efceabab962141ff0178c`. The actual host was Project Zomboid `42.22.2`, revision `3d39148846`, bundled Zulu Java `25.0.5+8-LTS`, and Mesa `26.2.6` llvmpipe on a 24-CPU Linux host. Every arm used 1280×800, the same private cache and native launch settings, a vanilla loopback server with 4 GiB heap, empty native Mods/Workshop lists, checksum checking, and an ordinary player at `[10720.5, 10195.5, 0]`. The stationary indoor scene included the same native character and chat panels. The normal `showSurvivalGuide=false` preference was fixed in every disposable arm before deciding measurements.

The paired workload used 30 seconds of warmup and 30 seconds measured per run. All ten native start/end gates and normal native exits passed. Baseline clients had no LuaBuddy namespace; enabled clients had the runtime ready with zero selected profiles. All clients had zero native mods. The dataset contains 3,996 completed presentation intervals, with 1,962 baseline and 2,034 enabled intervals. Independent checks matched every reported interval array to its selected Mesa rows and confirmed that each interval sum matched its measured window. The host launch input and all private fixture file hashes remained unchanged.

The values below are medians of five runs per arm, with the full run range in parentheses. Frame percentiles are computed within each run before taking the five-run median. CPU and resident memory describe the entire JVM/game process.

| Metric | Baseline median (range) | Enabled median (range) | Interpretation |
| --- | --- | --- | --- |
| Startup to usable world, s | 55.943 (52.451 to 69.909) | 60.649 (58.704 to 83.128) | +8.41%; inconclusive under variation. |
| Frame p50, ms | 73.045 (70.580 to 76.270) | 73.600 (56.430 to 86.650) | Context; no p50 acceptance limit. |
| Frame p95, ms | 96.035 (92.614 to 114.725) | 91.462 (70.690 to 121.650) | Difference below run spread. |
| Frame p99, ms | 119.644 (106.445 to 159.600) | 106.600 (80.186 to 170.968) | Difference below run spread. |
| CPU time, CPU-s | 320.57 (312.17 to 327.50) | 319.25 (278.91 to 415.16) | Context; approximately 30-second windows. |
| Resident memory, MiB | 9236.76 (9122.77 to 9356.33) | 9401.41 (9312.68 to 9523.14) | +164.65 MiB; above the nominal allowance, below run spread. |

The five-percent startup/p95, ten-percent p99, and 64 MiB resident-memory limits were not changed. The favorable frame-time medians do not establish a speedup. The startup and resident-memory point estimates also cannot establish a repeatable regression from this noisy dataset. End-of-run load observations ranged from 29.26 to 42.57 on 24 CPUs, despite other owned clients and builds being stopped. A separate unmeasured fixed-world profile, taken during the initial two-profile warmup of a setup attempt later rejected for UI navigation, attributed about 9.24 CPU cores to llvmpipe, about 0.38 core to C2 compilation, and 0.004 core to the readiness worker; llvmpipe threads often spent 30 to 38 percent of the sample waiting for CPU. Software rendering and host contention limit this workload. The protected running game was left untouched.

The observer uses Mesa Gallium's native `frametime` query. Installed Mesa computes wall time since the preceding renderer frame, writes each value to a line-buffered file, and continues collecting when the HUD is hidden. `GALLIUM_HUD_PERIOD=0` requests per-frame updates. Boundary row counts select consecutive intervals after warmup. These semantics were checked against the [Mesa environment-variable reference](https://docs.mesa3d.org/envvars.html#gallium-hud-period) and exact [26.2.6 source archive](https://archive.mesa3d.org/mesa-26.2.6.tar.xz). Both arms used identical instrumentation. A VM-managed daemon reads existing native UI/world state with fresh JNI local frames. The observer requests no breakpoint capability, changes no Java code or fields, and enables no global method tracing. Its common instrumentation cost was not independently isolated; the measured worker CPU figure does not quantify the complete HUD cost.

CPU and RSS come from the exact owned JVM's `/proc` records, using the actual host page size and clock tick frequency. Startup ends at an observed alive player in native `IngameState`, with exact account, viewport, role, profile/native-mod counts, and expected runtime presence. The same state is verified at the end, including the unchanged player position. Native UI visibility and completed work are required; an agent-load message or a file alone is insufficient.

The lifecycle workload used two owned test-content profiles and one JVM. It performed 11 no-op refreshes, 11 cooperative reloads, and six native reconnects, discarding the first cycle of each kind to leave 10, 10, and five measured samples. Every operation completed through native controls. The native log contains exactly 11 Refresh, 11 Reload, and seven startup operations, including the initial connection. After each operation and world resume, both real callback counters advanced from their recorded baseline. Shared generation IDs were checked for replacement and preservation without assuming adjacency. Native callback counts stayed at one owned and one foreign callback.

Temporary JNI identity references were cleared before one explicit GC request on the next poll. A fixed five-second settling interval preceded two seconds of RSS samples at 250 ms spacing. Heap used/committed bytes and weak-reference collection were recorded separately. Reload probes cover the replaced owned callback and its exported `LuaBuddyGrowth` table. Reconnect adds the old LuaBuddy namespace and foreign callback. All 46 retired probes were collected. The foreign module table, every JNI registration, and all native allocations were not weakly tracked.

| Lifecycle | Measured samples | Net RSS change, MiB | Net MiB per settled transition | Heap used first→last, MiB | Result |
| --- | --- | --- | --- | --- | --- |
| No-op Refresh | 10 | −11.22 | −1.25 | 1580→1570 | No repeatable resident growth observed in this window. |
| Cooperative Reload | 10 | −1.48 | −0.16 | 1580→1574 | No repeatable resident growth observed in this window. |
| Reconnect with LuaBuddy | 5 | +199.44 | +49.86 | 1642→1716 | Three of four transitions exceeded 4 MiB; investigation required. |
| Native-only reconnect control | 5 | +165.12 | +41.28 | 1660→1724 | Three of four transitions exceeded 4 MiB without LuaBuddy. |

Committed heap stayed at 3072 MiB in both reconnect scenarios. The native-only diagnostic used the same game/JVM, renderer, viewport, account, server, fixed scene, and GC/settle/sample policy. It loaded neither the product agent nor test profiles. A bounded map observation of its exact owned process showed the observer mapped and the product runtime absent. Each reconnect required an observed native menu transition, a new native Lua environment, the resumed ordinary player, zero namespace/profiles/native mods, and positive completed Mesa rows. It completed six raw cycles, discarded the first, captured 405 resumed-world frames, collected all six retired native-environment probes, and exited normally.

The native-only control demonstrates that substantial resident growth occurs without LuaBuddy. Its fresh-JVM history omitted the preceding Refresh/Reload operations, and the trends were not interleaved. Subtracting their difference would not establish incremental loader cost. Allocation attribution remains unresolved, and scoped object collection does not prove absence of every heap/native retention path. The process-growth investigation and noisy paired comparison therefore leave performance acceptance open.

The [Rust verification tool](../../proofs/performance/README.md) retains immutable binaries, exact source snapshots, raw intervals/process samples, native records, screenshots, map evidence, and complete post-exit log checks outside Git. The deciding comparison used observer `d8366f16d5a6cc0e41e546350005e5c8065915fcff92c6e6e51d5c4608552900` and driver `1ac9aa2f49bebc34f54036c308b7353e651542f51850bbfb08691ff49a6f785f`. The accepted lifecycle run used observer `9e56486303d3aa9a56a73ba5af910d053276ee7d8530189d98d5b35f81cad1e0` and driver `77f1a3027aadc810b8ab2666de1dd07dcda84f939fbd495a42dce54c3626d317`. The native-only control used observer `18f67a5390cc0c9451590167d1264357cda7df3afa408cd20f41ce77d1f9628b` and driver `272969db1bd3a258f4c7051e8a919de98de50b353fa49686c04277d4fe6cda73`. Later verifier-only reliability changes preserve these accepted identities and data.

Evidence directories under the LuaBuddy verification state root are `2026-11-09-rust-performance-deciding-832d2d86`, `2026-11-09-rust-performance-growth-navigation-832d2d86`, `2026-11-09-rust-performance-native-control-832d2d86`, and `2026-11-09-rust-performance-final-inputs`. Rejected pilots and incomplete setup attempts remain separately labeled and excluded. A rejected breakpoint observer had prevented product activation because of HotSpot's exclusive breakpoint capability; the final Mesa observer avoids that conflict, consistent with [OpenJDK 25's capability allocator](https://raw.githubusercontent.com/openjdk/jdk/jdk-25%2B36/src/hotspot/share/prims/jvmtiManageCapabilities.cpp). No proprietary game files or private fixture credentials are release contents.

All disposable private account caches, unvalidated recovery data, and fixture credential files were removed after verification. Owned clients/displays/scratch were reaped or removed, and the server owner confirmed native shutdown, closed ports, and fixture removal. Raw evidence and source identities remain available; a future rerun requires a newly primed owned fixture. Complete post-exit scans of all 12 accepted JVM logs found no targeted observer/JNI/runtime failure markers.

## November 10 hardware follow-up

The authorized real Steam test produced a new reproducible runtime, `17ffaedb4f2d0a59002a536e408f53628d3a6d9d2b47f6b18a8b07951205c64a`, with the Workshop fixes documented separately. A new hardware workload was declared before deciding data, retaining the numerical budget, five alternating pairs, 30-second warmup and measurement windows, and the existing variation rule. Its private vanilla Steam server uses a living ordinary player, zero native mods and zombies, the same indoor location, and native Real-time DayLength. Normal climate remains enabled; this slows time rather than freezing weather.

The installed MangoHud `v0.8.4` observer passed a non-deciding menu pilot on the NVIDIA context. Native initialization and mappings confirmed Steam, MangoHud and NVIDIA, with the product runtime absent in this baseline. The owned-window image rendered normally, and the client exited zero. Its 301 selected frame intervals sum to 5014.940 ms; their independent CSV elapsed span is 5015.158 ms and the observer window is 5013.810 ms. These are presentation-call intervals. They validate the logger's observed cadence for this pilot, not a baseline/enabled speed comparison or budget pass. The pilot used observer `1ca7e8b90471cbe0c8ba234b33061893bd210f22aa2c02b9882e802f9308d8da` and driver `9ce0357bba7ad9860711726692331963accdf5a075c6cfe872d676fdd7d2c073`.

The subsequent enabled world pilot produced zero accepted measurements. The desktop had locked while X11 still reported the game as focused; a diagnostic native stack showed window creation waiting in `glfwShowWindow`. The native ScreenSaver service independently reported active lock state. The runner hit its deadline and reaped only its owned client. The server observed no connection and unchanged saved clock/weather. This rejected attempt used driver `ce0279a43936f721a5199b4ddb896022c25aaa599964751bc65a425ea674e1bf` with the same observer. It is excluded from performance conclusions.

The existing-display driver checks native desktop lock state before setup, launch, UI input, and workload sampling. Locked or unavailable state refuses the operation. A real locked-session rerun refused before creating a game process. The later unlocked world pilots reached the ordinary living player, rendered the expected scene on NVIDIA, passed the frame-clock checks, and exited through native controls. These pilots validate the route rather than establish performance acceptance.

After normal unlock, the latest matched hardware attempt completed two alternating baseline/enabled pairs before desktop focus interrupted the fifth client. Each completed run used 30 seconds of warmup and 30 seconds of measurement. All four passed the start/end player, Steam, profile, runtime-presence, NVIDIA-mapping, frame-cadence, focused-window, targeted log, and native-exit checks. An independent audit matched all 7,107 reported intervals to the exact raw MangoHud rows, checked both clocks, and recomputed the reported percentiles. The table contains individual runs, not a completed five-pair comparison.

| Run | Arm | Startup to usable world, s | Frame p50, ms | Frame p95, ms | Frame p99, ms | Resident median, MiB | Intervals |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | baseline | 60.046 | 16.509 | 20.739 | 23.381 | 5906.12 | 1800 |
| 2 | enabled | 59.710 | 16.630 | 21.588 | 25.886 | 6067.52 | 1789 |
| 3 | baseline | 55.479 | 16.653 | 19.387 | 21.644 | 5840.07 | 1801 |
| 4 | enabled | 55.260 | 16.837 | 26.516 | 43.334 | 5495.59 | 1717 |

This attempt used runtime `17ffaedb4f2d0a59002a536e408f53628d3a6d9d2b47f6b18a8b07951205c64a`, observer `1ca7e8b90471cbe0c8ba234b33061893bd210f22aa2c02b9882e802f9308d8da`, and driver `f2db42f065b169d71996fcec4cb70a6007cf3556c4242a14f0080871158ccfbb`. The GPU was an NVIDIA GeForce RTX 2080 Ti with driver `615.78.08`. Ordinary presentation intervals cluster around the native 60 FPS cap; this workload does not measure maximum rendering throughput. Frame tails and whole-process RSS vary between runs, and the hardware is shared with other desktop workloads. No isolated limiter or repeatable loader cost is established by these four runs. MangoHud CPU power sensor warnings do not supply a CPU-watt measurement; that metric is not used.

Native compositor observations confirmed external desktop focus transitions while the session remained unlocked. Both the game's own focus API and the runner rejected those interrupted clients. An earlier attempt completed three runs before a similar rejection; those runs are retained separately and are not pooled into the latest comparison. The user then asked to play Zomboid and work from the findings already collected. Six required runs remain uncollected. The suite is incomplete, and no speedup, regression attribution, or performance-budget pass is claimed. The numerical budget and variation rule remain unchanged.

A separate Gamescope `3.17.0` headless feasibility probe reported direct NVIDIA OpenGL rendering through `glxinfo`, but the compositor crashed during teardown. No actual game workload was accepted through that route. It is not evidence of a ready background game verifier or a replacement performance result. Even a working isolated display would share CPU and GPU resources with simultaneous gameplay.

Evidence remains under `2026-11-10T06-16-26Z-steam-performance`, including `hardware-unlocked-world-pilot-02`, `hardware-native-focus-pilot`, the incomplete `hardware-deciding-17ff`, `hardware-deciding-17ff-02`, and `hardware-deciding-17ff-03` attempts, and the latter's `independent-audit.json`. Rejected clients remain excluded. The primed client cache, test profiles, server world, and generated credential/argument files were removed after the user's decision to stop. The private server completed its native save after Quit but did not exit; bounded signals to its verified PID were needed to reap it. Its ports are closed, the temporary compositor observer is unloaded, and no test client, server, display, or scheduled automation remains. The user's normal game was not controlled.

A later portable-test configuration correction produced release runtime `1d44f599e042c3b8ca02574cb4143a16b09ecc9fdfd909ac56e76b516c243697`. Its two-path reproducibility and 44-check native aggregate passed. It has no new GPU measurement. The Steam, normal-game startup, and partial hardware results above remain tied to `17ffaedb`; rebuilding does not replace the artifact identity of an earlier observation.

## November 13 event-dispatch optimization

The native lifecycle bridge in `0.1.0-rc.3` removes the per-event JVMTI local-frame reads. A separate [headless event-dispatch comparison](event-dispatch.md) records five alternating release pairs, verified callback counts, and full-fixture JFR attribution. Those measurements cover the changed event path. The incomplete graphical workload and the full-game performance budget retain their earlier status.

## December 1 breakpoint-capability result

Holding JVMTI breakpoint support (`can_generate_breakpoint_events`, `can_access_local_variables`, and `can_force_early_return`) made HotSpot run the whole game measurably slower, even with no breakpoint set. Earlier variant builds isolated this: an agent without those capabilities cost the same as no agent, either half of the request alone restored the cost, and relinquishing them after startup did not help. The product therefore requests them at `Agent_OnLoad` when an enabled native-extension approval exists or JVMTI cannot read the store-location properties, and the Workshop download observer moved from entry breakpoints to the native bridge.

Fifteen disposable 42.22.2 clients ran in five interleaved rounds that rotated the arm order: no agent, release runtime `42875308d083fe72c1aaf290d2bd55046280443fb986955d1efa2fbb74e02b35` from `df4d529`, and release runtime `c2b794195155bc54048b2b8188266adf241be988f0404f78b2b6b9b0ed627f72` with this change. Each client had a private Xvfb display at 1280×800, cache, home, and configuration, a copy of the template catalog, no selected profiles, `-nosteam -nosound -novoip`, `-XX:ActiveProcessorCount=4`, `LP_NUM_THREADS=4`, and the launcher's JVM options. Both LuaBuddy arms started the agent and a session; none reported Workshop downloads unavailable. The menu boundary is the game's own `STATE: exit zombie.gameStates.TermsOfServiceState` line. CPU is the client's `/proc` user plus system time. The loading pool is the summed CPU of the game's `pool-1-thread-*` threads at that boundary. Host load averaged 6 to 9 on 24 CPUs.

| Metric (median of 5, range) | No agent | `df4d529` | This change |
| --- | --- | --- | --- |
| CPU to main menu, CPU-s | 54.56 (54.02 to 57.24) | 63.10 (61.15 to 63.83) | 55.20 (54.12 to 56.40) |
| Loading pool CPU to menu, CPU-s | 6.18 (6.10 to 6.38) | 11.63 (11.38 to 12.12) | 6.09 (6.04 to 6.16) |
| CPU in first 60 s at menu, CPU-s | 165.52 (164.25 to 166.09) | 166.56 (165.69 to 168.58) | 165.12 (164.57 to 165.67) |
| Wall time to menu, s | 19.68 (19.57 to 21.21) | 20.59 (19.88 to 21.11) | 19.98 (19.87 to 20.71) |

The startup ranges of `df4d529` and this change do not overlap; this change falls within the no-agent range. The menu-idle difference is about one CPU-second per minute and smaller than the run spread. Software rendering dominates menu CPU in this setup. These clients did not measure world loading, gameplay, a hardware GPU, Windows, or the reported mini PC's power behavior.

## December 1 restoration design

With mods selected, the remaining cost was restoration on the game's thread as a joined world starts. Journals from three real 42.22.2 joins with 31 selected profiles (598 files, 10.2 MB of client and shared Lua) put restoration at 1.76, 1.84 and 2.06 s of wall time, about 1.67 CPU-s on the game's thread. Compiling took 726 to 746 ms, one file after another. Restoring saved Mod Options values took about 560 ms: each of 20 mods that registered settings calls the game's `PZAPI.ModOptions:load`, which reparses the whole `ModOptions.ini`, and a wrapper another mod adds makes each later call cost about 40 ms instead of 11. Running the mods' own code took about 85 ms, translations 52 ms, profile hooks 31 to 85 ms, file mounts 11 ms, and deciding the order about 35 ms. After the last mod, rebuilding the Options page took about 125 ms and writing `diagnostics.json` 45 to 314 ms, most of it waiting for the disk to flush the file.

Five changes move that work off the game's thread or make it cheaper:

- Kahlua's compiler keeps its working state in the objects each compilation creates. Its mutable statics are `FuncState.currentFile` and `currentfullFile`, which are copied only into each prototype's `file` and `filename` and which LuaBuddy overwrites with the chunk's own names, and `LuaCompiler.rewriteEvents`, which only the closure constructor reads. Independent files therefore compile on any attached JVM thread, up to eight at once; each closure is still made on the game's thread. While `rewriteEvents` is on, which the game leaves set after one of its own reloads fails to compile, the loader compiles on the game's thread in `loadstring`'s order instead.
- While a joined world loads, the background read that already warmed the disk also scans, patches and compiles the selection, on a quarter of the processors (one to four threads). Each file keeps its last compilation with a SHA-256 key of the chunk name and exact text, so the loader reuses what matches and compiles anything that changed, and an edited file does not keep its earlier revisions; a compilation under way on another thread is awaited rather than repeated. Returning to the menu releases them, including from a pass still running for an abandoned join, whose workers then publish nothing and do not hold back the next join's pass, so a reconnect, which passes through the menu, compiles again while its world loads. A join's own `OnMainMenuEnter`, raised by the game's Lua reset right after `OnGameBoot` while the game still counts as a client, releases nothing.
- Kahlua's lexer reads one character at a time, and `loadstring` feeds it an unbuffered `InputStreamReader`. Both compile paths now buffer that same default-charset decoder over the source's UTF-8 bytes, and the source-metadata stamp resolves its four `Prototype` fields once per file.
- Translations are read by the game's own parser on the worker threads and added on the game's thread in each mod's turn, read again there if a preload changed the language.
- The report is still replaced whole by a rename, but is serialized once and flushed to disk on another thread; a failed flush is written to standard error.

### Graphical world entry, buffered compiler only

Six fresh graphical clients joined an owned vanilla loopback server in three alternating pairs of `9fb5134` and `9fb5134` with only the buffered compiler and field reuse. Each used its own Mesa/Xvfb display, home, cache, ordinary account and character, the same 31 selections, four JVM processors, G1 with a 1728 MiB heap limit, the bundled JVM and `-nosteam`. Each reached the real `OnGameStart` dispatch and a ready world with a player, and loaded the same 27 mods (four IDs were not installed in this setup) from the same 351 files.

| World entry, ms (median and range) | `9fb5134` | Buffered compiler |
| --- | ---: | ---: |
| LuaBuddy startup operation | 1,094 (985–1,348) | 842 (830–986) |
| Game-thread CPU during the operation | 1,038 (942–1,289) | 817 (794–952) |
| Kahlua compilation and source metadata | 416 (414–542) | 278 (261–309) |
| From loader intent to ready after the game's dispatch | 1,805 (1,422–1,881) | 1,279 (1,267–1,427) |

Saved Mod Options took 314 ms (247–461) of the baseline operation. A baseline client measured 487 real `OnTick` dispatches at 250 µs median including every listener, of which 7.04 µs was outside the retained dispatcher. Opening the management window took 6.89 ms with 31 selections. The worker-thread design below was not measured in a graphical client.

### Headless restoration, all changes

A headless benchmark starts the real game classes and the production library in the game's JVM (`-Xms512m -Xmx3072m -XX:+UseZGC`), loads the game's base shared and client Lua, and restores a copy of the same 31 profiles, reading the mods in place through links. Without fonts and a renderer, 19 mods finish loading in every arm; the other 12 stop in their own code on missing UI state, identically. The cache was on tmpfs, so disk flushes are excluded. Arms were built from `git archive` of `9fb5134` (`210aae36…`), `0dad959` (worker and ahead-of-time compilation, `ac74fa61…`) and `7b6052d` (adding the buffered compiler, `508f7f72…`), in four rounds per scenario with rotated order, under host load averages of 14 to 25 on 24 CPUs. Background CPU is the whole JVM's from the world's boot to the start of restoration, including the disk read, garbage collection and JIT. Its reconnect rows start a new environment without passing through the menu, so they reuse the first join's compilations; in the game a reconnect passes through the menu and compiles ahead again, so expect first-join figures. Values are medians in ms with ranges.

| 24 cores, 3 s from boot to start | `9fb5134` | `0dad959` | `7b6052d` |
| --- | ---: | ---: | ---: |
| Background compile, wall | – | 455 (414–510) | 221 (213–228) |
| Background CPU | 620 (570–650) | 3,705 (3,350–4,300) | 1,875 (1,710–2,000) |
| First join, wall | 1,472 (1,422–1,561) | 211 (207–402) | 384 (323–392) |
| First join, game-thread CPU | 1,425 (1,382–1,528) | 154 (150–337) | 325 (262–326) |
| Compile on the game's thread | 1,053 (1,018–1,133) | 1.7 | 1.7 |
| Reconnect, wall | 1,202 (1,175–1,233) | 160 (144–224) | 137 (129–151) |
| Reconnect, game-thread CPU | 1,179 (1,145–1,215) | 138 (110–201) | 112 (108–114) |

| Four cores (`taskset`, shared with host load), 3 s from boot to start | `9fb5134` | `0dad959` | `7b6052d` |
| --- | ---: | ---: | ---: |
| Background compile, wall (one thread) | – | 949 (926–969) | 612 (587–630) |
| Background CPU | 635 (470–790) | 2,395 (2,250–2,570) | 1,685 (1,510–1,920) |
| First join, wall | 1,376 (1,282–1,484) | 323 (216–417) | 400 (374–409) |
| First join, game-thread CPU | 1,298 (1,224–1,384) | 232 (151–318) | 316 (301–323) |
| Reconnect, wall | 1,095 (1,063–1,159) | 157 (152–207) | 168 (148–171) |

With no time between boot and start, so that the loader races the background pass, the first join took 1,467 ms (1,367–1,569) at `9fb5134` and 400 ms (220–428) at `7b6052d`. The first-join rows of both candidates split into runs near 150 ms and near 320 ms of game-thread CPU; the slow-file journal charged the difference to `AreaTasksBootstrap.lua` during the benchmark JVM's first restoration. That timer includes execution of every nested import. Reconnect rows do not show it. On four cores the background pass adds about 1.05 CPU-s during world loading while the game's thread saves about 1.0 CPU-s after it, so the work moves rather than grows. A no-op **Load now** fell from 347–550 ms to 3–5 ms in an earlier comparison. Steady-state event dispatch is unchanged.

### AreaTasks on the first join

These measurements come from a headless fixture run by an audit on December 1; its raw artifacts were not retained, so treat the figures as indicative.

AreaTasks alone reproduced the split. Its bootstrap imports the task modules, which register their definitions immediately. After each registration, `AreaTasksRegistry.lua` sorts the entire task or category list (lines 65–66 and 136–137 in Workshop item 3793163745). The game's `stdlib.lua` uses the leftmost element as the quicksort pivot (lines 53–79), so it repeatedly partitions a list whose previous entries are already ordered. This fixture registered 72 tasks and 14 categories. Timing the original `table.sort` on the dispatching thread counted 86 calls.

Separate probes distinguished execution from compilation. A trace of the game's loaded-file list during dispatch recorded 125 hits and no misses or additions. A Java Flight Recorder capture without the sort timer recorded four HotSpot deoptimizations of `KahluaThread.luaMainloop` during the client phase. All four reported an unstable branch. There was one class load on the dispatching thread, for a string-pattern capture. Of 91 execution samples on that thread, 19 stopped directly in the interpreted loop and 23 directly in the JIT-compiled loop. Here "interpreted" describes how HotSpot executed Kahlua's Java bytecode. LuaBuddy already had the mods' compiled Lua prototypes.

Five alternating pairs of fresh headless JVMs compared stock HotSpot with synchronous compilation for the single Java method `se/krka/kahlua/vm/KahluaThread.luaMainloop` (`BackgroundCompilation: false` in the compiler directive). Both arms used the same release agent from `1bca996` (SHA-256 `27603fd8600369f00ef09659ca39dd399f95b916df6a550aedffca167d50d39f`), the bundled Java 25.0.5 JVM, ZGC, a 256–1700 MiB heap and affinity to CPUs 2–5 on a busy 24-CPU host. Each loaded base Lua, fired boot, waited three seconds, installed the sort timer, then fired game start. All ten reused 59 precompiled files (392,505 source bytes), published 201 translation entries, reached session-ready and produced identical ordered task IDs, category IDs and callback counts. The native loaded-file list stayed at 1,102 entries. These measurements cover the single-mod headless fixture; base UI scripts reported errors without a renderer.

| Metric, ms (median of five, full range) | Stock HotSpot | Synchronous loop compilation |
| --- | ---: | ---: |
| Restoration, game-thread CPU | 115 (80–310) | 77 (69–128) |
| Inside the 86 sorts, game-thread CPU | 67 (56–240) | 40 (37–46) |
| Restoration, elapsed | 977 (98–2,183) | 5,217 (4,422–8,857) |

In two consecutive stock runs, restoration used 80 and 310 ms of game-thread CPU. Sorting accounted for 184 ms of that 230 ms difference. Changing when HotSpot made compiled interpreter code available reduced sort CPU in every pair, but increased elapsed restoration time in every pair. The game thread can wait for the JVM compiler without accruing CPU time. The compiler directive was diagnostic only.

Running the bootstrap on a worker would publish registry entries and install live event callbacks from a foreign thread. Running it during precompile would make those effects visible before the selected lifecycle event. AreaTasks returns the same mutable definition it stores. Deferring the sort would expose a different order to subsequent callers, and inserting just the new entry in order would miss changes callers made to an earlier entry's sort key. These measurements support retaining the current execution boundary.

### Designs not taken

- Loading saved Mod Options once per batch: [runtime loading](../runtime.md#interface-and-diagnostics) promises each mod its saved values before its hook and late start/load replay, and AreaTasks and the NeatUI integrations wrap the game's `load` to migrate values and run callbacks that later profiles observe.
- A persistent bytecode cache: Kahlua's `Prototype.dump` drops source paths and local-variable names, so tracebacks and the game's debugger would differ; with compilation overlapping the loading screen it would save only background CPU.
- Restoring earlier during world loading: it breaks the documented `OnGameStart` and `OnCreateUI` timing.
- Filtering events in generated bytecode: `AGENTS.md` forbids generated Java, and the gain is under 1 µs per event.
- Skipping the raw file warm-up when the world then scans and compiles the same selection: in four rotated rounds it eliminated reads of 860 files (12,998,370 bytes) per join. Combined warm-up and precompile elapsed time was 734 ms (681–823) versus 750 ms (668–821). Whole-JVM CPU over the boot interval was 1,665 ms (1,620–1,890) versus 1,660 ms (1,560–1,770). The change also stopped warming translation files before the foreground workers needed them. The measured benefit did not justify removing that coverage. The foreground loader still reads current bytes and patch inputs before selecting a compiled prototype, preserving edits that arrive after prefetch.

## December 1 startup-resource assessment

The loader checks each selected mod for assets that require native startup before allowing live activation. On the 31-profile selection, one serial pass over those checks fell from 36.3 ms (35.9–40.7) to 13.9 ms (12.0–14.8). In the production loader, which assesses mods concurrently, the sum of their elapsed assessment times fell from 194 ms to 35 ms. The experiment did not establish a shorter overall restoration.

The scanner now reads the names in each resource directory once per root per assessment. A new assessment takes a fresh listing. The recursive tile search skips regular files with unrelated extensions. On Unix, an ordinary child directory's name can be appended to its parent's canonical path. The search still resolves symlinks, checks visited directory identities, and falls back to resolving unknown file types. Other platforms retain directory canonicalization. The activation proof covers two links back to an ancestor directory at one level, which a search that followed links without resolving them could not finish, and finds tiles through a directory link outside the mod.

### Four-core headless comparison

Four alternating pairs (AB, BA, AB, BA) used release runtimes from `012fa68` (SHA256 `93dec9c155c41ae271d87b9de961fd1d7607b3357b3cab0207c207bdb46e6c99`) and this change (`fe2b9f591072a098e8fa1895fbffc51df7d3951ac18a8e4d6ad10f9f04cb9d28`). Each arm ran in a fresh bundled Java 25.0.5 JVM with ZGC, a 256–1700 MiB heap and affinity to the same four logical CPUs. A disposable runtime-proof driver loaded the 42.22.2 game's base shared and client Lua, triggered native boot, waited three seconds, triggered native game start, and requested a refresh through LuaBuddy. Both arms used copies of the same 31 profile files, template catalog and 20,828-byte saved Mod Options file. Private cache directories linked to the installed mods. These runs used a shared host and a warm filesystem cache.

Every startup prepared 602 files totaling 10,317,102 bytes, reused 600 ahead-of-time compilations, published 4,260 translation entries and made ten per-mod saved-options calls. The same 19 mods loaded and the same 12 failed in the headless environment. Per-mod statuses, failure stages and messages (apart from fixture paths and JVM object identities), load order, recorded global and callback changes and translation counts matched across all eight runs. The subsequent refresh loaded no additional mods.

Values are medians with full ranges in milliseconds. Worker rows sum overlapping per-mod elapsed times. The preparation interval runs between the journal's resolution and first prepared-mod records and includes assessment, reading, patching, worker translations and compilation. The between-phase estimate uses journal timestamps and subtracts time spent inside each subsequent mod phase. It includes footprint recording and other bookkeeping.

| Stage or operation | Baseline | Changed |
| --- | ---: | ---: |
| Background file warm-up | 30.5 (20.4–36.0) | 26.4 (22.7–33.8) |
| Background precompile | 697 (682–745) | 703 (610–798) |
| Whole JVM CPU, boot to start | 1,745 (1,500–2,120) | 1,635 (1,580–1,740) |
| Resolution including discovery | 5.2 (4.8–5.4) | 5.8 (4.5–7.9) |
| Resolution to first prepared mod | 99.5 (63–107) | 84 (66–87) |
| **Eligibility, summed workers** | **194 (166–205)** | **35 (26–53)** |
| Source scanning and patching, summed workers | 78 (67–105) | 92 (54–186) |
| Compile and bind on game thread | 0.84 (0.83–0.93) | 0.92 (0.91–0.99) |
| Publish translations | 7.6 (5.1–11.8) | 9.0 (6.7–11.4) |
| Mount files | 24 (14–55) | 36 (25–53) |
| Shared mod code | 7.5 (6.2–9.9) | 7.9 (7.1–9.3) |
| Client mod code, including nested requires | 150 (84–232) | 247 (95–313) |
| Restore saved Mod Options | 329 (299–416) | 396 (375–411) |
| Preloads / after-hooks (separate medians) | 0.13 (0.13–0.20) / 0.18 (0.13–0.23) | 0.16 (0.13–0.19) / 0.17 (0.15–0.23) |
| Between-phase bookkeeping | 31 (25–38) | 32 (26–46) |
| Full startup operation, wall | 709 (634–842) | 850 (732–975) |
| Full startup operation, game-thread CPU | 553 (385–738) | 624 (586–734) |
| Subsequent refresh, wall | 3.23 (3.17–3.28) | 3.35 (3.26–4.21) |

A separate probe called each version of the production assessment serially on the same 31 profiles and discovered roots. Four alternating pairs on one CPU produced the serial times above, including process startup and reading profiles and templates. One Linux syscall trace per version counted 18,891 versus 3,905 file-related calls including directory reads. In particular, `readlink` fell from 10,216 to 1,243, `statx` from 4,481 to 911, and `getdents64` from 2,733 to 1,101. The classifications and limitation lists matched for all 31 profiles. This isolates the scanning improvement. In the full workload the largest remaining stages were the game's saved-options loader with mod wrappers and the mods' client code. The overall wall-time median rose by 141 ms, with overlapping ranges and higher medians in both those stages. These samples do not resolve the incremental effect on world-entry time. No graphical join, Options page rebuild, frame timing or power draw was measured in this comparison.
