#![cfg(any(
    target_os = "linux",
    all(windows, target_arch = "x86_64", target_env = "msvc")
))]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[cfg(target_os = "linux")]
fn test_jre(game: &Path) {
    let java = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join("java"))
        .find(|p| p.is_file())
        .expect("Installer integration checks require an actual JVM on PATH");
    fs::create_dir_all(game.join("jre64/bin")).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(java).unwrap(), game.join("jre64/bin/java"))
        .unwrap();
}

#[cfg(windows)]
fn junction(path: &Path, target: &Path) {
    // NTFS junctions do not need Administrator/Developer Mode and avoid copying
    // a whole private JRE into every independent test. Paths are data, not code.
    let output = Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command",
            "$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:LB_DEST -Target $env:LB_SOURCE | Out-Null"])
        .env("LB_DEST", path).env("LB_SOURCE", target).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
#[cfg(windows)]
fn test_jre(game: &Path) {
    let jdk = std::env::var_os("JAVA_HOME_25_X64")
        .or_else(|| std::env::var_os("JAVA_HOME"))
        .expect("Installer tests require JAVA_HOME pointing to a real x64 JDK");
    junction(&game.join("jre64"), Path::new(&jdk));
}

#[cfg(target_os = "linux")]
fn fixture_library() -> Vec<u8> {
    let mut elf = vec![0; 64];
    elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
    elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    elf[18..20].copy_from_slice(
        &(if cfg!(target_arch = "aarch64") {
            183u16
        } else {
            62u16
        })
        .to_le_bytes(),
    );
    elf
}

#[cfg(windows)]
fn fixture_library() -> Vec<u8> {
    // Identity fixture only. CI separately loads the actual packaged DLL into a JVM.
    let mut pe = vec![0; 512];
    pe[..2].copy_from_slice(b"MZ");
    pe[60..64].copy_from_slice(&128u32.to_le_bytes());
    pe[128..132].copy_from_slice(b"PE\0\0");
    pe[132..134].copy_from_slice(&0x8664u16.to_le_bytes());
    pe[148..150].copy_from_slice(&240u16.to_le_bytes());
    pe[150..152].copy_from_slice(&0x2002u16.to_le_bytes());
    pe[152..154].copy_from_slice(&0x020bu16.to_le_bytes());
    pe
}

struct Fixture {
    root: PathBuf,
    game: PathBuf,
    package: PathBuf,
    templates: PathBuf,
    runtime: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "luabuddy-cli-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let game = root.join("Steam library 雪").join("projectzomboid");
        let templates = root.join("templates");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir(&templates).unwrap();
        fs::write(game.join("projectzomboid.jar"), []).unwrap();
        #[cfg(windows)]
        fs::write(game.join("ProjectZomboid64.exe"), []).unwrap();
        let game = luabuddy::game_directory(&game).unwrap();
        test_jre(&game);
        fs::write(game.join("ProjectZomboid64.json"), serde_json::to_vec_pretty(&json!({"mainClass":"missing/InstallerFixture", "vmArgs":["-Xmx512m", "-Dunrelated=preserve me", "-javaagent:other.jar"], "custom":{"value":7}})).unwrap()).unwrap();
        fs::write(templates.join("Example.properties"), "id=Example\n").unwrap();
        let runtime = root.join(std::env::consts::DLL_SUFFIX);
        fs::write(&runtime, fixture_library()).unwrap();
        let package = root.join("package-one");
        let fixture = Self {
            root,
            game,
            package,
            templates,
            runtime,
        };
        fixture.package(&fixture.package);
        fixture
    }
    fn command(&self, command: &str, args: &[&str]) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_luabuddy"));
        cmd.arg(command);
        if matches!(
            command,
            "install"
                | "update"
                | "repair"
                | "verify"
                | "doctor"
                | "rollback"
                | "recover"
                | "uninstall"
                | "select"
                | "deselect"
                | "profiles"
        ) {
            cmd.arg("--game-dir").arg(self.game.parent().unwrap());
        }
        cmd.args(args).env_remove("PZ_GAME_DIR").output().unwrap()
    }
    fn success(&self, command: &str, args: &[&str]) -> Value {
        let result = self.command(command, args);
        assert!(
            result.status.success(),
            "{command}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
    fn package(&self, output: &Path) {
        self.success(
            "package",
            &[
                "--runtime",
                self.runtime.to_str().unwrap(),
                "--profiles-dir",
                self.templates.to_str().unwrap(),
                "--out",
                output.to_str().unwrap(),
            ],
        );
    }
    fn install(&self) -> Value {
        self.success("install", &["--package", self.package.to_str().unwrap()])
    }
    /// A package that differs from the first one by an extra template.
    fn next_package(&self, name: &str) -> PathBuf {
        fs::write(
            self.templates.join(format!("{name}.properties")),
            format!("id={name}\n"),
        )
        .unwrap();
        let output = self.root.join(format!("package-{name}"));
        self.package(&output);
        output
    }
    fn record(&self) -> Value {
        serde_json::from_slice(&fs::read(self.game.join(".luabuddy/native-install.json")).unwrap())
            .unwrap()
    }
    fn site(&self) -> Value {
        serde_json::from_slice(&fs::read(self.game.join("ProjectZomboid64.site.json")).unwrap())
            .unwrap()
    }
    fn profile_dir(&self) -> PathBuf {
        self.game.join(".luabuddy").join("profiles")
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Remove the junction entry itself before walking our disposable dir.
        #[cfg(windows)]
        fs::remove_dir(self.game.join("jre64")).unwrap();
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn empty_default_additive_selection_and_idempotence() {
    let f = Fixture::new();
    let base = fs::read(f.game.join("ProjectZomboid64.json")).unwrap();
    assert_eq!(f.install()["changed"], true);
    assert_eq!(fs::read_dir(f.profile_dir()).unwrap().count(), 0);
    let record = fs::read(f.game.join(".luabuddy/native-install.json")).unwrap();
    let site = fs::read(f.game.join("ProjectZomboid64.site.json")).unwrap();
    assert_eq!(f.install()["changed"], false);
    assert_eq!(
        record,
        fs::read(f.game.join(".luabuddy/native-install.json")).unwrap()
    );
    assert_eq!(
        site,
        fs::read(f.game.join("ProjectZomboid64.site.json")).unwrap()
    );
    assert_eq!(f.site()["custom"]["value"], 7);
    f.success(
        "install",
        &[
            "--package",
            f.package.to_str().unwrap(),
            "--mod",
            "Example",
            "--mod",
            "日本語 Workshop Mod",
        ],
    );
    let profiles = luabuddy_core::read_profiles(&f.profile_dir()).unwrap();
    assert_eq!(profiles.len(), 2);
    assert!(
        profiles
            .iter()
            .any(|p| p.id.as_str() == "日本語 Workshop Mod")
    );
    fs::write(
        f.profile_dir().join("Example.properties"),
        "id=Example\nenabled=false\n",
    )
    .unwrap();
    f.success(
        "install",
        &["--package", f.package.to_str().unwrap(), "--mod", "Example"],
    );
    assert_eq!(
        fs::read_to_string(f.profile_dir().join("Example.properties")).unwrap(),
        "id=Example\nenabled=false\n"
    );
    assert_eq!(
        base,
        fs::read(f.game.join("ProjectZomboid64.json")).unwrap()
    );
}

#[test]
fn package_rejects_corruption_and_unlisted_files() {
    let f = Fixture::new();
    f.success(
        "verify-package",
        &["--package", f.package.to_str().unwrap()],
    );
    fs::write(f.package.join("extra.so"), "unlisted").unwrap();
    assert_eq!(
        f.command(
            "verify-package",
            &["--package", f.package.to_str().unwrap()]
        )
        .status
        .code(),
        Some(2)
    );
    fs::remove_file(f.package.join("extra.so")).unwrap();
    let manifest: Value =
        serde_json::from_slice(&fs::read(f.package.join("manifest.json")).unwrap()).unwrap();
    fs::write(
        f.package.join(manifest["runtime"].as_str().unwrap()),
        "changed",
    )
    .unwrap();
    assert_eq!(
        f.command(
            "verify-package",
            &["--package", f.package.to_str().unwrap()]
        )
        .status
        .code(),
        Some(2)
    );
    assert!(!f.game.join("ProjectZomboid64.site.json").exists());
}

#[test]
fn package_template_format_is_checked_before_activation_with_valid_manifest_hashes() {
    for (name, content, error) in [
        (
            "profiles/metadata.json",
            "{\"version\":1}\n",
            "Unsupported profile template entry",
        ),
        (
            "profiles/nested/Extra.properties",
            "id=Extra\n",
            "Unsupported profile template entry",
        ),
        // A patch file listed with valid hashes still needs a template naming its hook.
        (
            "profiles/Orphan.patch",
            "file: client/A.lua\n<<<<<<< find\na\n=======\nb\n>>>>>>> replace\n",
            "has no template with hook=Orphan",
        ),
    ] {
        let f = Fixture::new();
        f.success(
            "verify-package",
            &["--package", f.package.to_str().unwrap()],
        );
        let path = f.package.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let manifest_path = f.package.join("manifest.json");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
        manifest["files"][name] = json!({
            "sha256":format!("{:x}", Sha256::digest(content.as_bytes())),
            "size":content.len(),
            "executable":false,
        });
        let mut manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
        manifest_bytes.push(b'\n');
        fs::write(&manifest_path, &manifest_bytes).unwrap();
        fs::write(
            f.package.join("manifest.sha256"),
            format!("{:x}  manifest.json\n", Sha256::digest(&manifest_bytes)),
        )
        .unwrap();
        let base = fs::read(f.game.join("ProjectZomboid64.json")).unwrap();
        for command in ["verify-package", "install"] {
            let result = f.command(command, &["--package", f.package.to_str().unwrap()]);
            assert_eq!(result.status.code(), Some(2));
            assert!(
                String::from_utf8_lossy(&result.stderr).contains(error),
                "{name}: {result:?}"
            );
        }
        assert_eq!(
            fs::read(f.game.join("ProjectZomboid64.json")).unwrap(),
            base
        );
        for path in [
            "ProjectZomboid64.site.json",
            ".luabuddy/native-install.json",
            ".luabuddy/native-transaction.json",
        ] {
            assert!(!f.game.join(path).exists());
        }
    }
}

#[test]
fn update_rollback_and_uninstall_preserve_user_edits() {
    let f = Fixture::new();
    f.install();
    let first = f.record()["current"]["package_digest"].clone();
    let mut before_update = f.site();
    before_update["custom"]["editedBeforeUpdate"] = json!(true);
    fs::write(
        f.game.join("ProjectZomboid64.site.json"),
        serde_json::to_vec(&before_update).unwrap(),
    )
    .unwrap();
    let second = f.next_package("Second");
    f.success(
        "update",
        &["--package", second.to_str().unwrap(), "--debug"],
    );
    // Reinstalling or repairing the same package keeps the rollback target.
    f.success("install", &["--package", second.to_str().unwrap()]);
    f.success(
        "repair",
        &["--package", second.to_str().unwrap(), "--no-debug"],
    );
    assert_ne!(f.record()["current"]["package_digest"], first);
    f.success("rollback", &[]);
    assert_eq!(f.record()["current"]["package_digest"], first);
    assert_eq!(f.site()["custom"]["editedBeforeUpdate"], true);
    let mut site = f.site();
    site["custom"]["userEdited"] = json!(true);
    site["vmArgs"]
        .as_array_mut()
        .unwrap()
        .push(json!("-DnewUnrelated=keep"));
    fs::write(
        f.game.join("ProjectZomboid64.site.json"),
        serde_json::to_vec(&site).unwrap(),
    )
    .unwrap();
    let verified = f.success("verify", &[]);
    assert_eq!(verified["problems"], json!([]));
    assert_eq!(verified["notes"].as_array().unwrap().len(), 1);
    let second_digest = f.record()["previous"]["package_digest"].clone();
    f.success("rollback", &[]);
    assert_eq!(f.record()["current"]["package_digest"], second_digest);
    assert_eq!(f.success("verify", &[])["notes"], json!([]));
    f.success("uninstall", &[]);
    let site = f.site();
    assert_eq!(site["custom"]["userEdited"], true);
    assert_eq!(site["custom"]["editedBeforeUpdate"], true);
    assert!(
        site["vmArgs"]
            .as_array()
            .unwrap()
            .contains(&json!("-DnewUnrelated=keep"))
    );
    assert!(
        !site["vmArgs"].as_array().unwrap().iter().any(|v| v
            .as_str()
            .unwrap()
            .starts_with("-agentpath:")
            || v.as_str().unwrap().starts_with("-Dluabuddy.config="))
    );
    assert_eq!(f.success("uninstall", &[])["changed"], false);
}

#[test]
fn rollback_restores_the_previous_profile_directory_for_reports_and_future_updates() {
    let f = Fixture::new();
    let a = f.root.join("profiles A 雪");
    let b = f.root.join("profiles B");
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let a_file = a.join("ChoiceA.properties");
    let b_file = b.join("ChoiceB.properties");
    let a_bytes = b"id=ChoiceA\nenabled=false\n";
    let b_bytes = b"id=ChoiceB\nenabled=true\n";
    fs::write(&a_file, a_bytes).unwrap();
    fs::write(&b_file, b_bytes).unwrap();
    let base = fs::read(f.game.join("ProjectZomboid64.json")).unwrap();
    let second = f.next_package("Second");
    for (command, package, directory) in [("install", &f.package, &a), ("update", &second, &b)] {
        f.success(
            command,
            &[
                "--package",
                package.to_str().unwrap(),
                "--profiles-dir",
                directory.to_str().unwrap(),
            ],
        );
    }
    let same_directory = |reported: &Value, original: &Path| {
        assert_eq!(
            fs::canonicalize(reported.as_str().unwrap()).unwrap(),
            fs::canonicalize(original).unwrap()
        );
    };
    let selected = |directory: &Path| {
        let record = f.record();
        same_directory(&record["profiles"], directory);
        let argument = format!("-Dluabuddy.config={}", record["profiles"].as_str().unwrap());
        let site = f.site();
        let args = site["vmArgs"].as_array().unwrap();
        assert_eq!(
            args.iter()
                .filter(|value| value.as_str().unwrap().starts_with("-Dluabuddy.config="))
                .collect::<Vec<_>>(),
            [&json!(argument)]
        );
        assert_eq!(f.record()["current"]["config_argument"], json!(argument));
        assert!(args.contains(&json!("-Dunrelated=preserve me")));
        assert!(args.contains(&json!("-javaagent:other.jar")));
        assert_eq!(site["custom"]["value"], 7);
        for result in [
            f.success("verify", &[]),
            f.success(
                "doctor",
                &["--cache-dir", f.root.join("empty-cache").to_str().unwrap()],
            ),
        ] {
            assert_eq!(result["ok"], true);
            assert_eq!(result["profiles"], record["profiles"]);
        }
    };
    same_directory(&f.success("rollback", &[])["profilesPreserved"], &a);
    selected(&a);
    f.success("update", &["--package", f.package.to_str().unwrap()]);
    selected(&a);
    for directory in [&b, &a] {
        same_directory(&f.success("rollback", &[])["profilesPreserved"], directory);
        selected(directory);
    }
    f.success("uninstall", &[]);
    assert_eq!(fs::read(a_file).unwrap(), a_bytes);
    assert_eq!(fs::read(b_file).unwrap(), b_bytes);
    assert_eq!(
        fs::read(f.game.join("ProjectZomboid64.json")).unwrap(),
        base
    );
}

#[test]
fn rollback_refuses_invalid_effective_profile_arguments_without_changing_the_installation() {
    let f = Fixture::new();
    f.install();
    f.success(
        "update",
        &[
            "--package",
            f.next_package("Second").to_str().unwrap(),
            "--profiles-dir",
            f.root.join("profiles-B").to_str().unwrap(),
        ],
    );
    let record = f.record();
    let record_path = f.game.join(".luabuddy/native-install.json");
    let site_path = f.game.join("ProjectZomboid64.site.json");
    let site = fs::read(&site_path).unwrap();
    for argument in [
        None,
        Some("-Dluabuddy.config".to_owned()),
        Some("-Dluabuddy.config=".to_owned()),
        Some("-Dluabuddy.config=relative".to_owned()),
        Some(format!("-Dluabuddy.config={}\n", f.root.display())),
        Some(format!("-Dluabuddy.config={}\r", f.root.display())),
        Some(format!("-Dluabuddy.config={}\0", f.root.display())),
    ] {
        let mut altered = record.clone();
        let prior_bytes: Vec<u8> =
            serde_json::from_value(altered["previous"]["site_bytes"].clone()).unwrap();
        let mut prior: Value = serde_json::from_slice(&prior_bytes).unwrap();
        let args = prior["vmArgs"].as_array_mut().unwrap();
        if let Some(argument) = argument {
            args.push(json!(argument));
        } else {
            args.retain(|value| !value.as_str().unwrap().starts_with("-Dluabuddy.config="));
        }
        altered["previous"]["site_bytes"] = json!(serde_json::to_vec(&prior).unwrap());
        let before = serde_json::to_vec(&altered).unwrap();
        fs::write(&record_path, &before).unwrap();
        let result = f.command("rollback", &[]);
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("profile directory"));
        assert_eq!(fs::read(&site_path).unwrap(), site);
        assert_eq!(fs::read(&record_path).unwrap(), before);
        assert!(!f.game.join(".luabuddy/native-transaction.json").exists());
    }
}

#[test]
fn repair_retains_modified_runtime_and_preserves_user_profiles() {
    let f = Fixture::new();
    f.install();
    let runtime = PathBuf::from(f.record()["current"]["runtime"].as_str().unwrap());
    fs::write(&runtime, "user modified runtime").unwrap();
    assert_eq!(f.command("verify", &[]).status.code(), Some(1));
    assert_eq!(
        f.command("install", &["--package", f.package.to_str().unwrap()])
            .status
            .code(),
        Some(2)
    );
    f.success("repair", &["--package", f.package.to_str().unwrap()]);
    f.success("verify", &[]);
    let backups: Vec<_> = fs::read_dir(f.game.join(".luabuddy/recovery"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read(&backups[0]).unwrap(), b"user modified runtime");
    let profile = f.profile_dir().join("UserSettings.properties");
    let original = "id=UserSettings\nenabled=false\nmount=true\n# preserve this comment\n";
    fs::write(&profile, original).unwrap();
    f.install();
    f.success("verify", &[]);
    f.success("uninstall", &[]);
    assert_eq!(fs::read_to_string(profile).unwrap(), original);
    assert_eq!(fs::read(&backups[0]).unwrap(), b"user modified runtime");
}

#[test]
fn install_reports_what_happened_to_each_requested_mod() {
    let f = Fixture::new();
    let directory = f.root.join("player's $profiles");
    fs::create_dir_all(&directory).unwrap();
    let off = directory.join("Off.properties");
    fs::write(&off, "id=Off\nenabled=false\n").unwrap();
    fs::write(directory.join("On.properties"), "id=On\n").unwrap();
    let result = f.success(
        "install",
        &[
            "--profiles-dir",
            directory.to_str().unwrap(),
            "--package",
            f.package.to_str().unwrap(),
            "--mod",
            "Example",
            "--mod",
            "Off",
            "--mod",
            "On",
        ],
    );
    let outcomes: Vec<_> = result["mods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["id"].as_str().unwrap(),
                entry["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            ("Example", "created"),
            ("Off", "existsDisabled"),
            ("On", "alreadyEnabled")
        ]
    );
    assert_eq!(result["mods"][0]["fromTemplate"], true);
    assert_eq!(fs::read_to_string(&off).unwrap(), "id=Off\nenabled=false\n");
    // The reported command enables the mod when run as printed.
    let command = result["mods"][1]["enableCommand"].as_str().unwrap();
    #[cfg(unix)]
    let mut shell = {
        let mut sh = Command::new("/bin/sh");
        sh.args(["-c", command]).env(
            "PATH",
            Path::new(env!("CARGO_BIN_EXE_luabuddy")).parent().unwrap(),
        );
        sh
    };
    #[cfg(windows)]
    let mut shell = {
        let mut ps = Command::new("powershell.exe");
        ps.args(["-NoProfile", "-NonInteractive", "-Command", command]);
        ps
    };
    let output = shell
        .current_dir(&f.root)
        .env("PZ_GAME_DIR", &f.game)
        .output()
        .unwrap();
    assert!(output.status.success(), "{command}: {output:?}");
    let profiles = luabuddy_core::read_profiles(&directory).unwrap();
    assert!(profiles.iter().all(|profile| profile.enabled));
    assert!(command.contains("--mod Off"));

    let result = f.command(
        "install",
        &["--package", f.package.to_str().unwrap(), "--mod", "example"],
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("but Example exists"));
}

#[test]
fn selection_commands_default_to_the_installed_profiles_and_templates() {
    let f = Fixture::new();
    fs::write(
        f.templates.join("Scoped.properties"),
        "id=Scoped\nexclude=client/skip.lua\n",
    )
    .unwrap();
    let package = f.root.join("package-scoped");
    f.package(&package);
    let missing = f.root.join("typo");
    let explicit = ["--profiles-dir", missing.to_str().unwrap()];
    for command in ["select", "deselect"] {
        let result = f.command(command, &["--mod", "Scoped"]);
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("--profiles-dir"));
        let result = f.command(command, &[&explicit[..], &["--mod", "Scoped"]].concat());
        assert_eq!(result.status.code(), Some(2));
        assert!(!missing.exists());
    }

    // The packaged executable installs its own package.
    let executable = package.join(format!("luabuddy{}", std::env::consts::EXE_SUFFIX));
    let run = |args: &[&str]| {
        let output = Command::new(&executable)
            .args(args)
            .arg("--game-dir")
            .arg(&f.game)
            .current_dir(&f.root)
            .env_remove("PZ_GAME_DIR")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(run(&["install"])["changed"], true);
    let selected = run(&["select", "--mod", "Scoped"]);
    assert_eq!(selected["profile"]["exclude"], json!(["client/skip.lua"]));
    let once = run(&["select", "--mod", "Example", "--once"]);
    assert_eq!(once["lifetime"], "next-game-process");
    let listed = f.success("profiles", &[]);
    assert_eq!(listed["profiles"][0]["id"], "Scoped");
    assert_eq!(listed["queuedForNextLaunch"][0]["id"], "Example");
    assert_eq!(listed["skippedAtNextLaunch"], json!([]));
    assert_eq!(f.success("deselect", &["--mod", "Scoped"])["changed"], true);
    let result = f.command("select", &["--mod", "scoped"]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("but Scoped exists"));
    let profiles = luabuddy_core::read_profiles(&f.profile_dir()).unwrap();
    assert_eq!(profiles.len(), 1);
    assert!(!profiles[0].enabled);
    assert_eq!(profiles[0].exclude, ["client/skip.lua"]);
}

#[test]
fn toggling_keeps_the_profile_size_and_the_queue_listing_is_disjoint() {
    let f = Fixture::new();
    f.install();
    f.success("select", &["--mod", "Example"]);
    let file = f.profile_dir().join("Example.properties");
    let size = || fs::metadata(&file).unwrap().len();
    f.success("deselect", &["--mod", "Example"]);
    let off = size();
    f.success("select", &["--mod", "Example"]);
    let on = size();
    for _ in 0..4 {
        f.success("deselect", &["--mod", "Example"]);
        assert_eq!(size(), off);
        f.success("select", &["--mod", "Example"]);
        assert_eq!(size(), on);
    }

    // A queued selection that a persistent profile now shadows is only skipped.
    f.success("select", &["--mod", "Shadowed", "--once"]);
    f.success("select", &["--mod", "Usable", "--once"]);
    fs::write(
        f.profile_dir().join("Shadowed.properties"),
        "id=Shadowed\nenabled=false\n",
    )
    .unwrap();
    let listed = f.success("profiles", &[]);
    assert_eq!(listed["queuedForNextLaunch"].as_array().unwrap().len(), 1);
    assert_eq!(listed["queuedForNextLaunch"][0]["id"], "Usable");
    assert_eq!(listed["skippedAtNextLaunch"].as_array().unwrap().len(), 1);

    // Installing a mod that is queued for one launch is refused, as selecting it is.
    let result = f.command(
        "install",
        &["--package", f.package.to_str().unwrap(), "--mod", "Usable"],
    );
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("queued for one future game launch"));
    assert!(!f.profile_dir().join("Usable.properties").exists());
}

#[cfg(unix)]
#[test]
fn paths_reached_through_links_install_but_linked_owned_directories_do_not() {
    use std::os::unix::fs::symlink;
    let f = Fixture::new();
    let real = f.root.join("var-home");
    fs::create_dir(&real).unwrap();
    let home = f.root.join("home");
    symlink(&real, &home).unwrap();
    let profiles = home.join("profiles");
    let args = [
        "--package",
        f.package.to_str().unwrap(),
        "--profiles-dir",
        profiles.to_str().unwrap(),
    ];
    let outside = f.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(f.game.join(".luabuddy")).unwrap();
    symlink(&outside, f.game.join(".luabuddy/native")).unwrap();
    assert_eq!(f.command("install", &args).status.code(), Some(2));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(f.game.join(".luabuddy/native")).unwrap();

    f.success("install", &args);
    assert_eq!(
        Path::new(f.record()["profiles"].as_str().unwrap()),
        real.canonicalize().unwrap().join("profiles")
    );
    assert_eq!(f.success("verify", &[])["ok"], true);
    f.success("select", &[&args[2..], &["--mod", "Example"]].concat());
    assert!(real.join("profiles/Example.properties").is_file());
    f.package(&home.join("packaged"));
    assert!(real.join("packaged/manifest.json").is_file());
}

#[cfg(unix)]
#[test]
fn discovery_lists_every_candidate_and_survives_unreadable_libraries() {
    let f = Fixture::new();
    let home = f.root.join("home");
    let native = home.join(".local/share/Steam");
    let flatpak = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
    let library = f.root.join("Library");
    let game = |library: &Path| {
        let game = library.join("steamapps/common/ProjectZomboid");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("projectzomboid.jar"), []).unwrap();
    };
    game(&native);
    game(&flatpak);
    game(&library);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_luabuddy"))
            .arg("discover")
            .args(args)
            .env("HOME", &home)
            .env_remove("PZ_GAME_DIR")
            .output()
            .unwrap()
    };
    let list = home.join("libraries.vdf");
    fs::write(&list, format!("\"path\" \"{}\"", library.display())).unwrap();
    std::os::unix::fs::symlink(&list, native.join("steamapps/libraryfolders.vdf")).unwrap();
    fs::write(flatpak.join("steamapps/libraryfolders.vdf"), b"\xff\xfe").unwrap();

    let output = run(&[]);
    assert_eq!(output.status.code(), Some(1));
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found["game"], Value::Null);
    assert_eq!(found["candidates"].as_array().unwrap().len(), 3);
    for searched in [&native, &flatpak, &library] {
        assert!(
            found["steamLibraries"]
                .as_array()
                .unwrap()
                .contains(&json!(searched))
        );
    }
    let warnings = found["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1);
    assert!(
        warnings[0]
            .as_str()
            .unwrap()
            .contains(flatpak.to_str().unwrap())
    );

    let output = run(&["--game-dir", f.game.to_str().unwrap()]);
    assert!(output.status.success());
    let found: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(found["game"], json!(f.game));
    assert_eq!(found["candidates"].as_array().unwrap().len(), 3);

    let ambiguous = Command::new(env!("CARGO_BIN_EXE_luabuddy"))
        .arg("verify")
        .env("HOME", &home)
        .env_remove("PZ_GAME_DIR")
        .output()
        .unwrap();
    assert_eq!(ambiguous.status.code(), Some(2));
    let message = String::from_utf8_lossy(&ambiguous.stderr).into_owned();
    for candidate in [&native, &flatpak, &library] {
        assert!(message.contains(candidate.to_str().unwrap()), "{message}");
    }
}

#[test]
fn case_collisions_fail_before_activation() {
    let f = Fixture::new();
    let result = f.command(
        "install",
        &[
            "--package",
            f.package.to_str().unwrap(),
            "--mod",
            "Example",
            "--mod",
            "example",
        ],
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(!f.game.join("ProjectZomboid64.site.json").exists());
    assert!(!f.game.join(".luabuddy/native-install.json").exists());
}

#[test]
fn immutable_template_repair_and_uninstall_preserve_user_files() {
    let f = Fixture::new();
    fs::create_dir_all(f.profile_dir()).unwrap();
    let original = "id=AutoAll\nenabled=false\nhook=AutoAll\n# preserve this comment\n";
    let profile_file = f.profile_dir().join("AutoAll.properties");
    fs::write(&profile_file, original).unwrap();
    f.install();
    let profile = luabuddy_core::read_profiles(&f.profile_dir())
        .unwrap()
        .remove(0);
    assert!(!profile.enabled);
    assert_eq!(profile.hook.as_deref(), Some("AutoAll"));
    assert_eq!(fs::read_to_string(&profile_file).unwrap(), original);
    let runtime = PathBuf::from(f.record()["current"]["runtime"].as_str().unwrap());
    let templates = runtime.parent().unwrap().join("profiles");
    assert_eq!(
        fs::read_to_string(templates.join("Example.properties")).unwrap(),
        "id=Example\n"
    );
    assert!(
        f.site()["vmArgs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str().unwrap().starts_with("-Dluabuddy.templates="))
    );
    fs::write(
        templates.join("Example.properties"),
        "user changed immutable template",
    )
    .unwrap();
    assert_eq!(f.command("verify", &[]).status.code(), Some(1));
    f.success("repair", &["--package", f.package.to_str().unwrap()]);
    assert_eq!(
        fs::read_to_string(templates.join("Example.properties")).unwrap(),
        "id=Example\n"
    );
    let repaired: Vec<_> = fs::read_dir(f.game.join(".luabuddy/recovery/templates"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(repaired.len(), 1);
    assert_eq!(
        fs::read_to_string(&repaired[0]).unwrap(),
        "user changed immutable template"
    );
    assert_eq!(fs::read_to_string(&profile_file).unwrap(), original);
    fs::write(
        templates.join("Example.properties"),
        "user changed immutable template",
    )
    .unwrap();
    f.success("uninstall", &[]);
    assert_eq!(
        fs::read_to_string(templates.join("Example.properties")).unwrap(),
        "user changed immutable template"
    );
    assert_eq!(fs::read_to_string(profile_file).unwrap(), original);
}

#[test]
fn interrupted_journal_recovers_every_applied_prefix_and_partial_stage() {
    let f = Fixture::new();
    fs::create_dir_all(f.profile_dir()).unwrap();
    let owned = f.game.join(".luabuddy/native/fault-owned");
    fs::create_dir_all(owned.parent().unwrap()).unwrap();
    let site = f.game.join("ProjectZomboid64.site.json");
    let before = b"before".to_vec();
    let after = b"after".to_vec();
    let old_site = serde_json::to_vec(&json!({"vmArgs":["-Dprevious=keep"]})).unwrap();
    let new_site = serde_json::to_vec(&json!({"vmArgs":["-Dnext=staged"]})).unwrap();
    for prefix in 0..=2 {
        fs::write(&owned, if prefix > 0 { &after } else { &before }).unwrap();
        fs::write(&site, if prefix > 1 { &new_site } else { &old_site }).unwrap();
        let stage = owned.with_file_name(".fault-owned.luabuddy-stage");
        fs::write(&stage, b"partial").unwrap();
        let journal = json!({"schema":1,"game":f.game,"profiles":f.profile_dir(),"changes":[{"path":owned,"before":before,"after":after,"executable":false},{"path":site,"before":old_site,"after":new_site,"executable":false}]});
        fs::write(
            f.game.join(".luabuddy/native-transaction.json"),
            serde_json::to_vec(&journal).unwrap(),
        )
        .unwrap();
        assert_eq!(f.success("recover", &[])["recovered"], true);
        assert_eq!(fs::read(&owned).unwrap(), before);
        assert_eq!(fs::read(&site).unwrap(), old_site);
        assert!(!stage.exists());
        assert!(!f.game.join(".luabuddy/native-transaction.json").exists());
    }
    let outside = f.root.join("foreign-file");
    fs::write(&outside, "foreign").unwrap();
    let malicious = json!({"schema":1,"game":f.game,"profiles":f.profile_dir(),"changes":[{"path":outside,"before":null,"after":b"foreign".to_vec(),"executable":false}]});
    fs::write(
        f.game.join(".luabuddy/native-transaction.json"),
        serde_json::to_vec(&malicious).unwrap(),
    )
    .unwrap();
    assert_eq!(f.command("recover", &[]).status.code(), Some(2));
    assert_eq!(fs::read_to_string(&outside).unwrap(), "foreign");
}

#[test]
fn journals_hold_no_generation_contents_and_recovery_drops_unselected_files() {
    let f = Fixture::new();
    f.install();
    let record = fs::read(f.game.join(".luabuddy/native-install.json")).unwrap();
    let site = fs::read(f.game.join("ProjectZomboid64.site.json")).unwrap();
    let digest = |data: &[u8]| format!("{:x}", Sha256::digest(data));
    // An update stopped after writing its generation and before selecting it:
    // one finished file, one still staged, one that a user replaced since.
    let generation = f.game.join(".luabuddy/native").join("a".repeat(64));
    fs::create_dir_all(generation.join("profiles")).unwrap();
    fs::create_dir_all(generation.join("licenses")).unwrap();
    let written = generation.join("runtime.so");
    let staged = generation.join("profiles/Staged.properties");
    let replaced = generation.join("licenses/Replaced.txt");
    fs::write(&written, "runtime").unwrap();
    fs::write(
        generation.join("profiles/.Staged.properties.luabuddy-stage"),
        "par",
    )
    .unwrap();
    fs::write(&replaced, "user content").unwrap();
    let journal = |drop: Value| {
        fs::write(
            f.game.join(".luabuddy/native-transaction.json"),
            serde_json::to_vec(&json!({"schema":1,"game":f.game,"profiles":f.profile_dir(),"changes":[],"drop":drop})).unwrap(),
        )
        .unwrap();
    };
    journal(json!({
        written.to_str().unwrap(): digest(b"runtime"),
        staged.to_str().unwrap(): digest(b"partial template"),
        replaced.to_str().unwrap(): digest(b"shipped content"),
    }));
    assert_eq!(f.success("recover", &[])["recovered"], true);
    assert!(!written.exists());
    assert!(!generation.join("profiles").exists());
    assert_eq!(fs::read_to_string(&replaced).unwrap(), "user content");
    assert_eq!(
        fs::read(f.game.join(".luabuddy/native-install.json")).unwrap(),
        record
    );
    assert_eq!(
        fs::read(f.game.join("ProjectZomboid64.site.json")).unwrap(),
        site
    );
    assert_eq!(f.success("verify", &[])["ok"], true);

    let outside = f.root.join("foreign-file");
    fs::write(&outside, "foreign").unwrap();
    journal(json!({outside.to_str().unwrap(): digest(b"foreign")}));
    assert_eq!(f.command("recover", &[]).status.code(), Some(2));
    assert!(outside.exists());
}

#[test]
fn an_interrupted_first_install_is_reported_and_recoverable() {
    let f = Fixture::new();
    let journal = f.game.join(".luabuddy").join("native-transaction.json");
    fs::create_dir_all(f.profile_dir()).unwrap();
    let selected = f.profile_dir().join("Example.properties");
    fs::write(&selected, "id=Example\n").unwrap();
    fs::write(
        &journal,
        serde_json::to_vec(&json!({"schema":1,"game":f.game,"profiles":f.profile_dir(),"changes":[{"path":selected,"before":null,"after":b"id=Example\n".to_vec(),"executable":false}]})).unwrap(),
    )
    .unwrap();
    for command in ["verify", "doctor"] {
        let result = f.command(command, &[]);
        assert_eq!(result.status.code(), Some(1));
        let report: Value = serde_json::from_slice(&result.stdout).unwrap();
        let problem = report["problems"][0].as_str().unwrap();
        assert!(problem.contains(journal.to_str().unwrap()), "{problem}");
        assert!(problem.contains("recover"), "{problem}");
    }
    let status = luabuddy::installation_status(&f.game).unwrap_err();
    assert!(status.to_string().contains(journal.to_str().unwrap()));
    assert_eq!(f.success("recover", &[])["recovered"], true);
    assert!(!selected.exists());
    assert!(luabuddy::installation_status(&f.game).unwrap().is_none());
}

#[test]
fn an_unusable_journal_is_named_and_does_not_prevent_removal() {
    let f = Fixture::new();
    f.install();
    let journal = f.game.join(".luabuddy").join("native-transaction.json");
    fs::write(&journal, b"garbage").unwrap();
    let args = ["--package", f.package.to_str().unwrap()];
    for (command, args) in [("recover", &[][..]), ("rollback", &[]), ("install", &args)] {
        let result = f.command(command, args);
        assert_eq!(result.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(journal.to_str().unwrap()),
            "{result:?}"
        );
    }
    let removed = f.success("uninstall", &[]);
    assert_eq!(removed["changed"], true);
    let copy = removed["invalidJournalPreserved"].as_str().unwrap();
    assert_eq!(fs::read(copy).unwrap(), b"garbage");
    assert!(!journal.exists());
    assert!(!f.game.join("ProjectZomboid64.site.json").exists());
    assert!(!f.game.join(".luabuddy/native-install.json").exists());
}

#[test]
fn retired_generations_leave_no_directories() {
    let f = Fixture::new();
    f.install();
    for name in ["Second", "Third"] {
        f.success(
            "update",
            &["--package", f.next_package(name).to_str().unwrap()],
        );
    }
    let native = f.game.join(".luabuddy/native");
    assert_eq!(fs::read_dir(&native).unwrap().count(), 2);
    f.success("rollback", &[]);
    f.success("uninstall", &[]);
    assert!(!native.exists());
    assert!(f.profile_dir().is_dir());
}

#[test]
fn diagnostics_reflect_failed_incomplete_invalid_and_stale_reports_without_writes() {
    let f = Fixture::new();
    f.install();
    let cache = f.root.join("private-cache");
    fs::create_dir_all(cache.join("LuaBuddy")).unwrap();
    let path = cache.join("LuaBuddy/diagnostics.json");
    let mut report = json!({"schemaVersion":1,"kind":"loader-initialization","version":"0.1.0","session":"00000000-0000-4000-8000-000000000001-1","operation":"startup","target":null,"gameVersion":"fixture","javaVersion":"25","configDirectory":f.profile_dir(),"startedAt":"2026-11-09T00:00:00Z","completedAt":"2026-11-09T00:00:01Z","durationMs":1000,"mods":{},"summary":{"loaded":0,"serverLoaded":0,"failed":0,"disabled":0,"pending":0},"error":null});
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    assert_eq!(
        f.success("diagnostics", &["--cache-dir", cache.to_str().unwrap()])["reportStatus"],
        "completed"
    );
    report["configDirectory"] = json!(f.root.join("different-profile-selection"));
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    let stale = f.success("doctor", &["--cache-dir", cache.to_str().unwrap()]);
    assert_eq!(stale["warnings"].as_array().unwrap().len(), 1);
    report["completedAt"] = Value::Null;
    report["durationMs"] = Value::Null;
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    let incomplete = f.command("diagnostics", &["--cache-dir", cache.to_str().unwrap()]);
    assert_eq!(incomplete.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&incomplete.stdout).unwrap()["reportStatus"],
        "incomplete"
    );
    report["error"] = json!("The requested generation was refused");
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    let failed = f.command("diagnostics", &["--cache-dir", cache.to_str().unwrap()]);
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&failed.stdout).unwrap()["reportStatus"],
        "failed"
    );
    report["schemaVersion"] = json!(999);
    let invalid = serde_json::to_vec(&report).unwrap();
    fs::write(&path, &invalid).unwrap();
    assert_eq!(
        f.command("diagnostics", &["--cache-dir", cache.to_str().unwrap()])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(fs::read(&path).unwrap(), invalid);
}

#[test]
fn a_package_without_bundled_profiles_keeps_a_usable_empty_template_directory() {
    let f = Fixture::new();
    fs::remove_file(f.templates.join("Example.properties")).unwrap();
    let package = f.root.join("empty-catalog-package");
    f.package(&package);
    f.success("install", &["--package", package.to_str().unwrap()]);
    let runtime = PathBuf::from(f.record()["current"]["runtime"].as_str().unwrap());
    let templates = runtime.parent().unwrap().join("profiles");
    assert!(templates.is_dir());
    assert!(luabuddy_core::read_profiles(&templates).unwrap().is_empty());
    assert!(
        luabuddy_core::read_profiles(&f.profile_dir())
            .unwrap()
            .is_empty()
    );
    fs::remove_dir(f.profile_dir()).unwrap();
    assert_eq!(f.command("verify", &[]).status.code(), Some(1));
}

#[test]
fn installation_status_keeps_owned_identity_when_user_profiles_are_invalid() {
    let f = Fixture::new();
    assert!(luabuddy::installation_status(&f.game).unwrap().is_none());
    f.install();
    let record = f.record();
    let profile = f.profile_dir().join("UserPreference.properties");
    let content = b"id=UserPreference\nunsupported=preserve-me\n";
    fs::write(&profile, content).unwrap();

    let status = luabuddy::installation_status(&f.game)
        .unwrap()
        .expect("a validated installation remains present");
    assert_eq!(status.package_version, record["current"]["package_version"]);
    assert_eq!(status.package_digest, record["current"]["package_digest"]);
    assert!(!status.problems.is_empty());
    assert!(luabuddy::verify_install(&f.game).is_err());
    assert_eq!(f.command("verify", &[]).status.code(), Some(2));

    assert_eq!(f.success("uninstall", &[])["changed"], true);
    assert_eq!(fs::read(&profile).unwrap(), content);
    assert!(luabuddy::installation_status(&f.game).unwrap().is_none());
}

#[test]
fn installation_status_refuses_malformed_or_mismatched_receipt_ownership() {
    let f = Fixture::new();
    f.install();
    let receipt = f.game.join(".luabuddy/native-install.json");
    let original = fs::read(&receipt).unwrap();
    fs::write(&receipt, b"not a native installation record").unwrap();
    assert!(luabuddy::installation_status(&f.game).is_err());

    let mut mismatched: Value = serde_json::from_slice(&original).unwrap();
    mismatched["game"] = json!(f.root.join("another-game"));
    fs::write(&receipt, serde_json::to_vec(&mismatched).unwrap()).unwrap();
    assert!(luabuddy::installation_status(&f.game).is_err());
    assert_eq!(
        fs::read(&receipt).unwrap(),
        serde_json::to_vec(&mismatched).unwrap()
    );
    fs::write(receipt, original).unwrap();
}

#[cfg(target_os = "linux")]
fn cancel_dialog_marker(f: &Fixture) -> PathBuf {
    let helpers = f.root.join("helpers");
    fs::create_dir(&helpers).unwrap();
    let source = f.root.join("dialog_dispatcher.rs");
    fs::write(
        &source,
        r#"use std::{env, fs, path::Path, process};
fn main() {
    let invoked = env::args_os().next().expect("an executable name is supplied");
    fs::write(env::var_os("LUABUDDY_TEST_DIALOG_MARKER").expect("a marker is supplied"), invoked.as_encoded_bytes()).expect("the marker is writable");
    if Path::new(&invoked).file_name().is_some_and(|name| name == "zenity") {
        process::exit(1);
    }
    process::exit(99);
}
"#,
    )
    .unwrap();
    let dispatcher = f.root.join("dialog-dispatcher");
    let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition=2024", "--crate-name=dialog_dispatcher"])
        .arg(&source)
        .arg("-o")
        .arg(&dispatcher)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::os::unix::fs::symlink(dispatcher, helpers.join("zenity")).unwrap();
    f.root.join("dialog-invocation")
}

#[cfg(target_os = "linux")]
fn graphical_command(f: &Fixture, marker: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_luabuddy"));
    command
        .current_dir(&f.root)
        .env("DISPLAY", ":unavailable-test-display")
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_CURRENT_DESKTOP", "GNOME")
        .env("PATH", "helpers")
        .env("LUABUDDY_TEST_DIALOG_MARKER", marker)
        .env_remove("PZ_GAME_DIR");
    command
}

#[cfg(target_os = "linux")]
#[test]
fn explicit_cli_boundaries_do_not_open_graphical_setup() {
    let f = Fixture::new();
    let marker = cancel_dialog_marker(&f);
    let help = graphical_command(&f, &marker).arg("help").output().unwrap();
    assert!(help.status.success());
    assert!(!help.stdout.is_empty());
    assert!(!marker.exists(), "explicit help must not open a dialog");

    let json = graphical_command(&f, &marker)
        .args(["setup", "--json"])
        .output()
        .unwrap();
    assert_eq!(json.status.code(), Some(2));
    assert!(json.stdout.is_empty());
    assert!(String::from_utf8_lossy(&json.stderr).contains("--json"));
    assert!(!marker.exists(), "JSON rejection must precede any dialog");

    let headless = graphical_command(&f, &marker)
        .arg("setup")
        .arg("--package")
        .arg(&f.package)
        .arg("--game-dir")
        .arg(&f.game)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    assert_eq!(headless.status.code(), Some(2));
    assert!(headless.stdout.is_empty());
    assert!(!headless.stderr.is_empty());
    assert!(
        !marker.exists(),
        "headless refusal must not launch a helper"
    );
    assert!(!f.game.join(".luabuddy").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn graphical_cancel_preserves_symlinked_helper_invocation_and_game_files() {
    let f = Fixture::new();
    let marker = cancel_dialog_marker(&f);
    let base = fs::read(f.game.join("ProjectZomboid64.json")).unwrap();
    let output = graphical_command(&f, &marker)
        .arg("setup")
        .arg("--package")
        .arg(&f.package)
        .arg("--game-dir")
        .arg(&f.game)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let invoked = PathBuf::from(String::from_utf8(fs::read(marker).unwrap()).unwrap());
    assert_eq!(invoked.file_name(), Some(std::ffi::OsStr::new("zenity")));
    assert_eq!(
        base,
        fs::read(f.game.join("ProjectZomboid64.json")).unwrap()
    );
    assert!(!f.game.join(".luabuddy").exists());
}

#[test]
fn existing_launcher_override_is_restored_byte_for_byte() {
    let f = Fixture::new();
    let site = f.game.join("ProjectZomboid64.site.json");
    let custom = br#"{ "vmArgs": ["-Xms400m", "-Dspace=keep this"], "custom": 73 }"#;
    fs::write(&site, custom).unwrap();
    let vanilla = fs::read(f.game.join("ProjectZomboid64.json")).unwrap();
    f.install();
    assert_eq!(f.site()["custom"], 73);
    assert_eq!(f.record()["jvm"]["architecture"], std::env::consts::ARCH);
    assert_eq!(f.success("verify", &[])["runtimeVerified"], false);
    f.success("uninstall", &[]);
    assert_eq!(fs::read(&site).unwrap(), custom);
    assert_eq!(
        fs::read(f.game.join("ProjectZomboid64.json")).unwrap(),
        vanilla
    );
}

const FRESH_BASE: &[u8] =
    br#"{"mainClass":"updated","vmArgs":["-Xmx2g","-Dunrelated=preserve me","-javaagent:other.jar","-Dsteam=new"],"classpath":["updated.jar"],"custom":{"value":7}}"#;

fn unowned_args(site: &Value) -> Vec<&str> {
    site["vmArgs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .filter(|arg| !arg.starts_with("-agentpath:") && !arg.starts_with("-Dluabuddy."))
        .collect()
}

#[test]
fn a_steam_update_to_the_base_launcher_reaches_the_override() {
    for command in ["update", "repair", "rollback", "uninstall"] {
        let f = Fixture::new();
        f.install();
        if command == "rollback" {
            let second = f.next_package("Second");
            f.success("update", &["--package", second.to_str().unwrap()]);
        }
        fs::write(f.game.join("ProjectZomboid64.json"), FRESH_BASE).unwrap();
        let inspect = f.command("verify", &[]);
        assert_eq!(inspect.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&inspect.stdout).contains("base launcher JSON changed"));
        if matches!(command, "update" | "repair") {
            f.success(command, &["--package", f.package.to_str().unwrap()]);
        } else {
            f.success(command, &[]);
        }
        assert_eq!(
            fs::read(f.game.join("ProjectZomboid64.json")).unwrap(),
            FRESH_BASE
        );
        if command != "uninstall" {
            let site = f.site();
            assert_eq!(site["mainClass"], "updated");
            assert_eq!(site["classpath"], json!(["updated.jar"]));
            assert_eq!(
                unowned_args(&site),
                [
                    "-Xmx2g",
                    "-Dunrelated=preserve me",
                    "-javaagent:other.jar",
                    "-Dsteam=new"
                ]
            );
            assert_eq!(f.success("verify", &[])["problems"], json!([]));
            f.success("uninstall", &[]);
        }
        assert!(!f.game.join("ProjectZomboid64.site.json").exists());
    }
}

#[test]
fn a_steam_update_keeps_the_settings_a_user_changed_in_the_override() {
    for uninstall_first in [false, true] {
        let f = Fixture::new();
        f.install();
        let mut site = f.site();
        site["personal"] = json!("never overwrite me");
        for arg in site["vmArgs"].as_array_mut().unwrap() {
            if arg == "-Xmx512m" {
                *arg = json!("-Xmx9g");
            }
        }
        fs::write(
            f.game.join("ProjectZomboid64.site.json"),
            serde_json::to_vec(&site).unwrap(),
        )
        .unwrap();
        fs::write(f.game.join("ProjectZomboid64.json"), FRESH_BASE).unwrap();
        if !uninstall_first {
            f.install();
            assert_eq!(f.success("verify", &[])["problems"], json!([]));
        }
        f.success("uninstall", &[]);
        let site = f.site();
        assert_eq!(site["personal"], "never overwrite me");
        assert_eq!(site["mainClass"], "updated");
        assert_eq!(site["classpath"], json!(["updated.jar"]));
        let args = unowned_args(&site);
        assert!(args.contains(&"-Xmx9g") && args.contains(&"-Dsteam=new"));
        // The user's heap follows any the base sets, and the JVM uses the last one.
        assert!(
            args.iter()
                .rposition(|arg| *arg == "-Xmx9g")
                .is_some_and(|mine| args[mine..].iter().all(|arg| *arg != "-Xmx2g"))
        );
    }
}

#[test]
fn records_without_a_base_keep_working() {
    for base_changed in [false, true] {
        let f = Fixture::new();
        f.install();
        let mut record = f.record();
        record.as_object_mut().unwrap().remove("base_bytes");
        fs::write(
            f.game.join(".luabuddy/native-install.json"),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        if base_changed {
            fs::write(f.game.join("ProjectZomboid64.json"), FRESH_BASE).unwrap();
        }
        let verified = f.success("verify", &[]);
        assert_eq!(
            verified["notes"].as_array().unwrap().len(),
            usize::from(base_changed)
        );
        // Without the old base, a difference cannot be told from a user edit.
        f.install();
        assert_eq!(f.site()["mainClass"], "missing/InstallerFixture");
        if base_changed {
            fs::remove_file(f.game.join("ProjectZomboid64.site.json")).unwrap();
            f.success("repair", &["--package", f.package.to_str().unwrap()]);
            assert_eq!(f.site()["mainClass"], "updated");
        }
        assert_eq!(f.success("verify", &[])["notes"], json!([]));
        f.success("uninstall", &[]);
        assert!(!f.game.join("ProjectZomboid64.site.json").exists());
    }
}

/// Steam's base launcher as installers before the native one left it: with
/// LuaBuddy's own arguments written into it.
const LEGACY_BASE: &[u8] = br#"{"mainClass":"missing/InstallerFixture","vmArgs":["-Xmx512m","-Dunrelated=preserve me","-javaagent:other.jar","-Dluabuddy.earlyUI=true","-Dluabuddy.config=/old/profiles","-javaagent:.luabuddy/ZombieBuddy.jar=patches_jar=.luabuddy/LuaBuddy.jar:luabuddy"],"custom":{"value":7}}"#;
const STEAM_ARGS: [&str; 3] = [
    "-Xmx512m",
    "-Dunrelated=preserve me",
    "-javaagent:other.jar",
];

/// Asserts the notes are only the one naming every leftover argument in
/// Steam's base, or none.
fn leftover_notes(result: &Value, leftover: bool) {
    let notes = result["notes"].as_array().unwrap();
    assert_eq!(notes.len(), usize::from(leftover), "{result}");
    if leftover {
        let note = notes[0].as_str().unwrap();
        for argument in [
            "-Dluabuddy.earlyUI=true",
            "-Dluabuddy.config=/old/profiles",
            "ZombieBuddy.jar",
        ] {
            assert!(note.contains(argument), "{note}");
        }
        assert!(!note.contains("-Xmx512m"), "{note}");
    }
}

fn forget_base(f: &Fixture) {
    let mut record = f.record();
    record.as_object_mut().unwrap().remove("base_bytes");
    fs::write(
        f.game.join(".luabuddy/native-install.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
}

#[test]
fn luabuddy_arguments_left_in_steams_base_are_not_user_settings() {
    for recorded in [true, false] {
        let f = Fixture::new();
        let base = f.game.join("ProjectZomboid64.json");
        fs::write(&base, LEGACY_BASE).unwrap();
        f.install();
        let site = f.site();
        assert_eq!(unowned_args(&site), STEAM_ARGS);
        for leftover in ["/old/profiles", "earlyUI", "ZombieBuddy"] {
            assert!(!site.to_string().contains(leftover), "{leftover}");
        }
        if !recorded {
            forget_base(&f);
        }
        let verified = f.success("verify", &[]);
        assert_eq!(verified["problems"], json!([]));
        leftover_notes(&verified, true);
        // Steam rewriting its file without them changes none of its settings.
        fs::write(&base, br#"{"mainClass":"missing/InstallerFixture","vmArgs":["-Xmx512m","-Dunrelated=preserve me","-javaagent:other.jar"],"custom":{"value":7}}"#).unwrap();
        let verified = f.success("verify", &[]);
        assert_eq!(
            (&verified["problems"], &verified["notes"]),
            (&json!([]), &json!([]))
        );
        fs::write(&base, LEGACY_BASE).unwrap();
        // Reinstalling finds the override unedited and follows Steam again, so
        // a Steam update then reaches it.
        f.install();
        fs::write(&base, FRESH_BASE).unwrap();
        f.install();
        let site = f.site();
        assert_eq!(site["mainClass"], "updated");
        assert_eq!(
            unowned_args(&site),
            [
                "-Xmx2g",
                "-Dunrelated=preserve me",
                "-javaagent:other.jar",
                "-Dsteam=new"
            ]
        );
        let verified = f.success("verify", &[]);
        assert_eq!(
            (&verified["problems"], &verified["notes"]),
            (&json!([]), &json!([]))
        );
        assert_eq!(fs::read(&base).unwrap(), FRESH_BASE);
    }
}

#[test]
fn uninstall_removes_an_override_that_differs_from_steams_base_only_by_luabuddy() {
    for recorded in [true, false] {
        let f = Fixture::new();
        let base = f.game.join("ProjectZomboid64.json");
        fs::write(&base, LEGACY_BASE).unwrap();
        f.install();
        if !recorded {
            forget_base(&f);
        }
        let removed = f.success("uninstall", &[]);
        assert!(
            !f.game.join("ProjectZomboid64.site.json").exists(),
            "{removed}"
        );
        leftover_notes(&removed, true);
        assert_eq!(fs::read(&base).unwrap(), LEGACY_BASE);
    }
}

#[test]
fn windows_records_with_a_base_digest_follow_a_steam_update() {
    let f = Fixture::new();
    f.install();
    let mut edited = f.site();
    edited["personal"] = json!("mine");
    fs::write(
        f.game.join("ProjectZomboid64.site.json"),
        serde_json::to_vec(&edited).unwrap(),
    )
    .unwrap();
    let base = f.game.join("ProjectZomboid64.json");
    let original: Value = serde_json::from_slice(&fs::read(&base).unwrap()).unwrap();
    let mut digested = serde_json::to_vec_pretty(&original).unwrap();
    digested.push(b'\n');
    let mut record = f.record();
    let fields = record.as_object_mut().unwrap();
    fields.remove("base_bytes");
    fields.insert(
        "windows_base_digest".into(),
        json!(format!("{:x}", Sha256::digest(&digested))),
    );
    fs::write(
        f.game.join(".luabuddy/native-install.json"),
        serde_json::to_vec(&record).unwrap(),
    )
    .unwrap();
    assert_eq!(f.success("verify", &[])["ok"], true);
    // Reinstalling before Steam's update is what records the base itself.
    f.install();
    fs::write(&base, FRESH_BASE).unwrap();
    assert_eq!(f.command("verify", &[]).status.code(), Some(1));
    f.install();
    assert_eq!(f.site()["mainClass"], "updated");
    assert_eq!(f.site()["personal"], "mine");
    assert_eq!(f.success("verify", &[])["ok"], true);
}

#[test]
fn an_unreadable_override_is_named_and_set_aside() {
    let broken = b"{ \"vmArgs\": [ broken";
    for command in ["repair", "uninstall"] {
        let f = Fixture::new();
        f.install();
        let site = f.game.join("ProjectZomboid64.site.json");
        fs::write(&site, broken).unwrap();
        let verified = f.command("verify", &[]);
        assert_eq!(verified.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&verified.stdout).contains("ProjectZomboid64.site.json"),
            "{verified:?}"
        );
        let args = ["--package", f.package.to_str().unwrap()];
        let result = f.command("install", &args);
        assert_eq!(result.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("ProjectZomboid64.site.json"),
            "{result:?}"
        );
        let result = f.success(command, if command == "repair" { &args } else { &[] });
        let copy = result["invalidLauncherPreserved"].as_str().unwrap();
        assert!(Path::new(copy).starts_with(f.game.join(".luabuddy/recovery")));
        assert_eq!(fs::read(copy).unwrap(), broken);
        if command == "repair" {
            assert_eq!(f.success("verify", &[])["ok"], true);
        } else {
            assert!(!site.exists());
        }
    }
}

#[test]
fn repair_refuses_a_different_package() {
    let f = Fixture::new();
    f.install();
    let installed = f.record()["current"]["package_digest"].clone();
    let second = f.next_package("Second");
    let supplied = format!(
        "{:x}",
        Sha256::digest(fs::read(second.join("manifest.json")).unwrap())
    );
    let result = f.command("repair", &["--package", second.to_str().unwrap()]);
    assert_eq!(result.status.code(), Some(2));
    let message = String::from_utf8_lossy(&result.stderr).into_owned();
    for expected in [installed.as_str().unwrap(), &supplied, "update"] {
        assert!(message.contains(expected), "{message}");
    }
    assert_eq!(f.record()["current"]["package_digest"], installed);
}

#[test]
fn a_held_installer_lock_refuses_and_a_leftover_lock_file_does_not() {
    let f = Fixture::new();
    f.install();
    let site = f.game.join("ProjectZomboid64.site.json");
    let before = fs::read(&site).unwrap();
    let held = fs::OpenOptions::new()
        .write(true)
        .open(f.game.join(".luabuddy/install.lock"))
        .unwrap();
    held.lock().unwrap();
    for command in ["uninstall", "recover", "rollback"] {
        let result = f.command(command, &[]);
        assert_eq!(result.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&result.stderr).contains("install.lock"));
    }
    assert_eq!(fs::read(&site).unwrap(), before);
    // Closing alone may not release it: a process another test is starting can
    // briefly hold a copy of this descriptor, and the lock lives until the last
    // copy closes. Unlocking releases it regardless.
    held.unlock().unwrap();
    drop(held);
    // Older releases identified the owner by file contents and an empty file wedged them.
    fs::write(f.game.join(".luabuddy/native-install.lock"), "").unwrap();
    assert_eq!(f.success("uninstall", &[])["changed"], true);
}

#[cfg(windows)]
#[test]
fn windows_refuses_a_destination_junction() {
    let f = Fixture::new();
    let state = f.game.join(".luabuddy");
    fs::create_dir(&state).unwrap();
    let args = ["--package", f.package.to_str().unwrap()];

    let outside = f.root.join("unrelated storage");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("sentinel"), b"keep").unwrap();
    junction(&state.join("native"), &outside);
    assert_eq!(f.command("install", &args).status.code(), Some(2));
    assert!(!f.game.join("ProjectZomboid64.site.json").exists());
    assert_eq!(fs::read(outside.join("sentinel")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    fs::remove_dir(state.join("native")).unwrap();
}

#[cfg(windows)]
#[test]
fn renamed_exe_is_not_a_windows_runtime_and_locked_dll_is_not_removed() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let result = f.command(
        "package",
        &[
            "--runtime",
            env!("CARGO_BIN_EXE_luabuddy"),
            "--profiles-dir",
            f.templates.to_str().unwrap(),
            "--out",
            f.root.join("bad-pe").to_str().unwrap(),
        ],
    );
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("PE32+ DLL"));
    f.install();
    let site = f.game.join("ProjectZomboid64.site.json");
    let runtime = PathBuf::from(f.record()["current"]["runtime"].as_str().unwrap());
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&runtime)
        .unwrap();
    let result = f.command("uninstall", &[]);
    assert_eq!(result.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&result.stderr).contains("Close the game, then run recover"));
    assert!(!site.exists());
    assert!(runtime.exists());
    drop(held);
    f.success("recover", &[]);
    assert!(!runtime.exists());
    assert!(!site.exists());
}

#[test]
fn uninstall_does_not_need_the_new_vendor_schema_or_discard_prior_edits() {
    for original_site in [false, true] {
        let f = Fixture::new();
        let site = f.game.join("ProjectZomboid64.site.json");
        let base = f.game.join("ProjectZomboid64.json");
        let original = br#"{ "vmArgs": ["-Xmx3g"], "personal": "keep original bytes" }"#;
        if original_site {
            fs::write(&site, original).unwrap();
        }
        f.install();
        if !original_site {
            let mut config = f.site();
            config["editBeforeUpdate"] = json!(7);
            fs::write(&site, serde_json::to_vec(&config).unwrap()).unwrap();
            f.success(
                "update",
                &["--package", f.package.to_str().unwrap(), "--debug"],
            );
        }
        fs::write(&base, br#"{"windows":{"newVmArgs":["-Xmx1g"]}}"#).unwrap();
        // An override that predates LuaBuddy is the user's and follows no base.
        let verify = f.command("verify", &[]);
        assert_eq!(
            verify.status.code(),
            Some(if original_site { 0 } else { 1 })
        );
        assert!(String::from_utf8_lossy(&verify.stdout).contains("base launcher JSON changed"));
        // Even while the vendor config is absent, owned removal is possible.
        fs::remove_file(&base).unwrap();
        f.success("uninstall", &[]);
        if original_site {
            assert_eq!(fs::read(&site).unwrap(), original);
        } else {
            assert_eq!(f.site()["editBeforeUpdate"], 7);
            assert!(!fs::read_to_string(&site).unwrap().contains("-agentpath:"));
        }
    }
}

#[test]
fn a_mods_patch_file_ships_with_its_hook_and_profiles_reports_bad_ones() {
    let f = Fixture::new();
    let edit = "file: client/A.lua\n<<<<<<< find\na\n=======\nb\n>>>>>>> replace\n";
    fs::write(
        f.templates.join("Hooked.properties"),
        "id=Hooked\nhook=Hooked\n",
    )
    .unwrap();
    fs::write(f.templates.join("Hooked.patch"), edit).unwrap();
    let package = f.root.join("package-patched");
    f.package(&package);
    assert_eq!(
        fs::read_to_string(package.join("profiles/Hooked.patch")).unwrap(),
        edit
    );
    assert_eq!(
        f.success("verify-package", &["--package", package.to_str().unwrap()])["ok"],
        true
    );

    // A patch file belongs to a hook a template names, and must parse.
    for (name, text, error) in [
        ("Orphan.patch", edit, "has no template with hook=Orphan"),
        (
            "Hooked.properties",
            "id=Hooked\nhook=Hooked\npatch=Hooked.patch\n",
            "names patch=; ship Hooked.patch beside it",
        ),
        (
            "Hooked.patch",
            "file: client/A.lua\n",
            "client/A.lua has no edits",
        ),
    ] {
        let original = fs::read(f.templates.join(name)).ok();
        fs::write(f.templates.join(name), text).unwrap();
        let out = f.root.join(format!("refused-{name}"));
        let result = f.command(
            "package",
            &[
                "--runtime",
                f.runtime.to_str().unwrap(),
                "--profiles-dir",
                f.templates.to_str().unwrap(),
                "--out",
                out.to_str().unwrap(),
            ],
        );
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(error),
            "{name}: {result:?}"
        );
        assert!(!out.exists());
        match original {
            Some(original) => fs::write(f.templates.join(name), original).unwrap(),
            None => fs::remove_file(f.templates.join(name)).unwrap(),
        }
    }

    // Installed, the hook's file sits with the templates and the profile reaches it.
    f.success("install", &["--package", package.to_str().unwrap()]);
    let templates = luabuddy::installed_directories(&f.game).unwrap().templates;
    assert_eq!(
        fs::read_to_string(templates.join("Hooked.patch")).unwrap(),
        edit
    );
    f.success("select", &["--mod", "Hooked"]);
    let listed = f.success("profiles", &[]);
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["patchProblems"], json!([]));

    // A user's own patch file is checked as the game would read it.
    let profile = f.profile_dir().join("Hooked.properties");
    let text = fs::read_to_string(&profile).unwrap();
    fs::write(&profile, format!("{text}patch=Mine.patch\n")).unwrap();
    fs::write(
        f.profile_dir().join("Mine.patch"),
        "file: client/B.lua\n<<<<<<< find\nx\n",
    )
    .unwrap();
    let result = f.command("profiles", &[]);
    assert_eq!(result.status.code(), Some(1));
    let listed: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(listed["ok"], false);
    assert_eq!(listed["patchProblems"][0]["stage"], "patch");
    assert_eq!(
        listed["patchProblems"][0]["message"],
        "line 2: the edit starting here never ends with >>>>>>> replace"
    );
    assert!(
        listed["patchProblems"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("Mine.patch")
    );

    // A profile queued for the next launch has its patch files checked too.
    fs::write(&profile, &text).unwrap();
    let once = f.success("select", &["--mod", "Example", "--once"]);
    let queued = PathBuf::from(once["profile"]["file"].as_str().unwrap());
    let queued_text = fs::read_to_string(&queued).unwrap();
    fs::write(&queued, format!("{queued_text}patch=Missing.patch\n")).unwrap();
    let result = f.command("profiles", &[]);
    assert_eq!(result.status.code(), Some(1));
    let listed: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(listed["queuedForNextLaunch"][0]["id"], "Example");
    assert_eq!(listed["patchProblems"].as_array().unwrap().len(), 1);
    assert!(
        listed["patchProblems"][0]["path"]
            .as_str()
            .unwrap()
            .ends_with("Missing.patch")
    );
}
