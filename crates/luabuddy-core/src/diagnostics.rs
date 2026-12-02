use crate::{CoreError, ModId, ReplayEvent};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// The `schemaVersion` of the diagnostics report, independent of the package schema.
pub const SCHEMA_VERSION: u32 = 1;
/// The report's `kind` while the loader initializes.
pub const KIND: &str = "loader-initialization";
/// Where the report lives, relative to the game's cache directory.
pub const REPORT_PATH: &str = "LuaBuddy/diagnostics.json";

#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModStatus {
    Prepared,
    Loaded,
    ServerLoaded,
    Disabled,
    Failed,
    Quarantined,
    RestartRequired,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModDiagnostic {
    pub status: ModStatus,
    pub stage: String,
    pub profile: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub traceback: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub java_traceback: Option<String>,
    pub source_count: usize,
    pub generation: u64,
    /// Milliseconds spent in each step of the last attempt to load it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub timings_ms: BTreeMap<String, f64>,
    #[serde(flatten)]
    pub configuration: ProfileDiagnostic,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProfileDiagnostic {
    pub roots: Vec<PathBuf>,
    pub requires: Vec<ModId>,
    pub before: Vec<ModId>,
    pub after: Vec<ModId>,
    pub preload: Vec<String>,
    pub replay: Vec<ReplayEvent>,
    pub hook: Option<String>,
    pub cleanup: Option<String>,
    pub live_policy: Option<crate::profile::LivePolicy>,
    pub activation_limit: Option<String>,
    #[serde(default)]
    pub patch: Vec<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticReport {
    pub schema_version: u32,
    pub kind: String,
    pub version: String,
    #[serde(default)]
    pub debug: bool,
    pub session: String,
    pub operation: String,
    pub target: Option<ModId>,
    pub game_version: String,
    pub java_version: String,
    pub config_directory: PathBuf,
    pub started_at: String,
    pub completed_at: Option<String>,
    pub duration_ms: Option<f64>,
    pub mods: BTreeMap<ModId, ModDiagnostic>,
    pub summary: BTreeMap<String, usize>,
    pub error: Option<String>,
}

impl DiagnosticReport {
    pub fn finish(&mut self, completed_at: String, duration_ms: f64) -> Result<(), CoreError> {
        if !duration_ms.is_finite() || duration_ms < 0.0 {
            return Err(CoreError::new(
                "diagnostics",
                "Duration must be finite and nonnegative",
            ));
        }
        self.completed_at = Some(completed_at);
        self.duration_ms = Some(duration_ms);
        self.summary = [
            "loaded",
            "serverLoaded",
            "failed",
            "disabled",
            "pending",
            "restartRequired",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), 0))
        .collect();
        for detail in self.mods.values() {
            let key = match detail.status {
                ModStatus::Loaded => "loaded",
                ModStatus::ServerLoaded => "serverLoaded",
                ModStatus::Failed | ModStatus::Quarantined => "failed",
                ModStatus::Disabled => "disabled",
                ModStatus::Prepared => "pending",
                ModStatus::RestartRequired => "restartRequired",
            };
            if let Some(count) = self.summary.get_mut(key) {
                *count += 1;
            }
        }
        Ok(())
    }

    pub fn write(&self, destination: &Path) -> Result<(), CoreError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let directory = destination.parent().ok_or_else(|| {
            CoreError::new("diagnostics", "Report destination must have a parent")
        })?;
        fs::create_dir_all(directory)
            .map_err(|e| CoreError::new("diagnostics", e.to_string()).at(directory))?;
        let temporary = directory.join(format!(
            ".diagnostics-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut text = serde_json::to_vec_pretty(self)
                .map_err(|e| CoreError::new("diagnostics", e.to_string()).at(&temporary))?;
            text.push(b'\n');
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)
                .map_err(|e| CoreError::new("diagnostics", e.to_string()).at(&temporary))?;
            file.write_all(&text)
                .map_err(|e| CoreError::new("diagnostics", e.to_string()).at(&temporary))?;
            publish(&temporary, destination, file)
                .map_err(|e| CoreError::new("diagnostics", e.to_string()).at(destination))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

// One worker, and at most one waiting file per destination. Once a newer
// report replaces it, flushing a still-queued file cannot protect that path.
fn publish(temporary: &Path, destination: &Path, file: File) -> std::io::Result<()> {
    use std::sync::{Mutex, PoisonError};
    static PENDING: Mutex<Option<BTreeMap<PathBuf, File>>> = Mutex::new(None);
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    // Queue in rename order so an older writer cannot displace the current file.
    fs::rename(temporary, destination)?;
    if let Some(queue) = pending.as_mut() {
        queue.insert(destination.to_owned(), file);
        return Ok(());
    }
    *pending = Some(BTreeMap::from([(destination.to_owned(), file)]));
    let worker = std::thread::Builder::new()
        .name("LuaBuddy diagnostics".into())
        .spawn(|| {
            loop {
                let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
                let Some((path, file)) = pending.as_mut().and_then(BTreeMap::pop_first) else {
                    *pending = None;
                    return;
                };
                drop(pending);
                flush(&file, &path);
            }
        });
    if worker.is_err() {
        let files = pending.take().unwrap_or_default();
        drop(pending);
        for (path, file) in files {
            flush(&file, &path);
        }
    }
    Ok(())
}

fn flush(file: &File, destination: &Path) {
    if let Err(error) = file.sync_all() {
        let _ = writeln!(
            std::io::stderr(),
            "[LuaBuddy] {} could not be flushed to the disk: {error}",
            destination.display()
        );
    }
}
