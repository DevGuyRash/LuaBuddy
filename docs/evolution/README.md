# Design records and evidence

These records explain how LuaBuddy's current design was reached and what earlier runs established. Each result applies to the artifact and scope it names, not to later releases. For current behavior, start with [runtime behavior](../runtime.md), [verification](../verification.md) and [compatibility](../compatibility.md).

| Record | What it covers |
| --- | --- |
| [request.md](request.md) | The original Rust evolution plan and its goals |
| [status.md](status.md) | Where the Rust evolution stands |
| [decisions.tsv](decisions.tsv) | Decisions made while the Rust implementation was first built, with reasons and evidence |
| [parity.md](parity.md) | What the Rust migration kept, replaced or removed from the earlier implementation |
| [behavior.md](behavior.md) | The current Rust behavior ledger, one row per behavior |
| [verification-report.md](verification-report.md) | Verification of the Rust migration |
| [activation.md](activation.md) | Late client restoration versus the game's normal startup selection |
| [install.md](install.md) | Installing, updating, repairing and removing a native package |
| [ui.md](ui.md) | The in-game mod manager |
| [workshop.md](workshop.md) | The Workshop adapter and activation evidence |
| [patcher.md](patcher.md) | The Rust patch engine and extension ABI |
| [jvm-patcher.md](jvm-patcher.md) | The JVM patch adapter |
| [extensions.md](extensions.md) | Installing and activating compiled Rust extensions |
| [event-dispatch.md](event-dispatch.md) | Native event dispatch and its headless benchmark |
| [performance-budget.md](performance-budget.md) | The performance acceptance workload |
| [performance.md](performance.md) | Native performance evidence |
| [reproducible.md](reproducible.md) | Reproducing the Linux release byte for byte |
