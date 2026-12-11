use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("workspace root")
        .to_path_buf()
}

/// Concatenated production sources for a split module: facade file + sibling dir.
fn read_source_tree(root: &Path, facade: &str, dir: &str) -> String {
    let base = root.join("apps/clipline-app/src");
    let mut out = String::new();
    out.push_str(&fs::read_to_string(base.join(facade)).unwrap_or_else(|err| panic!("read {facade}: {err}")));
    out.push('\n');
    let dir_path = base.join(dir);
    if dir_path.is_dir() {
        let mut entries: Vec<_> = fs::read_dir(&dir_path)
            .unwrap_or_else(|err| panic!("read {dir}: {err}"))
            .map(|entry| entry.expect("dir entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect();
        entries.sort();
        for path in entries {
            out.push_str(&fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display())));
            out.push('\n');
        }
    }
    out
}

fn unix_day_for_iso_date(value: &str) -> i64 {
    let mut parts = value.split('-');
    let mut year: i64 = parts
        .next()
        .expect("date year")
        .parse()
        .expect("numeric year");
    let month: i64 = parts
        .next()
        .expect("date month")
        .parse()
        .expect("numeric month");
    let day: i64 = parts
        .next()
        .expect("date day")
        .parse()
        .expect("numeric day");
    assert!(parts.next().is_none(), "date must be YYYY-MM-DD: {value}");
    assert!((1..=12).contains(&month), "invalid date month: {value}");
    assert!((1..=31).contains(&day), "invalid date day: {value}");

    year -= i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

fn assert_not_past(value: &str, subject: &str) {
    let today = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time after epoch")
        .as_secs() as i64
        / 86_400;
    assert!(
        today <= unix_day_for_iso_date(value),
        "{subject} expired on {value}; review and update its policy"
    );
}

fn rust_sources_below(root: &Path) -> Vec<PathBuf> {
    let mut pending = vec![root.to_path_buf()];
    let mut sources = Vec::new();
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory).expect("read Rust source directory") {
            let path = entry.expect("Rust source entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().and_then(|value| value.to_str()) == Some("rs") {
                sources.push(path);
            }
        }
    }
    sources
}

#[test]
fn unsafe_application_platform_helpers_live_under_the_windows_module() {
    let source_root = workspace_root().join("apps/clipline-app/src");
    let windows_root = source_root.join("windows");
    let sources = rust_sources_below(&source_root);
    for symbol in [
        "CredWriteW",
        "CredReadW",
        "CredDeleteW",
        "CredFree",
        "CREDENTIALW",
        "ShellExecuteW",
        "GetDiskFreeSpaceExW",
        "MoveFileExW",
    ] {
        let owners: Vec<_> = sources
            .iter()
            .filter(|path| fs::read_to_string(path).unwrap().contains(symbol))
            .collect();
        assert!(!owners.is_empty(), "expected a Windows owner for {symbol}");
        assert!(
            owners.iter().all(|path| path.starts_with(&windows_root)),
            "{symbol} must be confined below {} but appears in {owners:?}",
            windows_root.display()
        );
    }

    let duplicate_clocks: Vec<_> = sources
        .iter()
        .filter(|path| {
            path.file_name().and_then(|name| name.to_str()) != Some("util.rs")
                && fs::read_to_string(path).unwrap().contains("fn unix_now(")
        })
        .collect();
    assert!(
        duplicate_clocks.is_empty(),
        "Unix wall-clock helpers must be shared from util.rs: {duplicate_clocks:?}"
    );

    let duplicate_wide_terminators: Vec<_> = sources
        .iter()
        .filter(|path| !path.starts_with(&windows_root))
        .filter(|path| {
            let source = fs::read_to_string(path).unwrap();
            source.contains("chain(std::iter::once(0))") || source.contains("chain(Some(0))")
        })
        .collect();
    assert!(
        duplicate_wide_terminators.is_empty(),
        "NUL-terminated UTF-16 conversion must use windows::wide_null: {duplicate_wide_terminators:?}"
    );
}

#[test]
fn capture_diagnostics_and_snapshot_names_match_production_behavior() {
    let root = workspace_root();
    // Split modules: concatenate facade + child dir, then strip `mod tests` bodies per file.
    fn production_tree(root: &Path, facade: &str, dir: &str) -> String {
        let mut out = String::new();
        for path in std::iter::once(root.join(facade)).chain({
            let mut entries: Vec<_> = fs::read_dir(root.join(dir))
                .unwrap_or_else(|err| panic!("read {dir}: {err}"))
                .map(|entry| entry.expect("dir entry").path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
                .collect();
            entries.sort();
            entries.into_iter()
        }) {
            let source = fs::read_to_string(&path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            // Cut everything from the first `mod tests {` in each file (test bodies only trail).
            let production = source.split_once("mod tests {").map(|(head, _)| head).unwrap_or(&source);
            out.push_str(production);
            out.push('\n');
        }
        out
    }
    let capture = root.join("crates/clipline-capture/src");
    let wasapi_production = production_tree(&capture, "windows/wasapi.rs", "windows/wasapi");
    let ffmpeg_production = production_tree(&capture, "ffmpeg_encoder.rs", "ffmpeg_encoder");

    for removed in [
        "AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK",
        "VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK",
        "AudioProcessInfo",
        "ProcessOutput",
        "enumerate_output_processes",
        "start_process_output",
    ] {
        assert!(
            !wasapi_production.contains(removed),
            "removed process-loopback API remains in production: {removed}"
        );
    }
    assert!(!wasapi_production.contains("InitPropVariantFromBuffer"));
    assert!(
        !wasapi_production.contains("eprintln!"),
        "production WASAPI diagnostics must use the typed diagnostic route"
    );
    assert!(
        !ffmpeg_production.contains("eprintln!"),
        "production FFmpeg reader diagnostics must not print ad hoc"
    );

    let setup =
        fs::read_to_string(root.join("apps/clipline-app/src/app/setup.rs")).expect("read app setup");
    let install = setup
        .find("install_diagnostic_handler(|event|")
        .expect("capture diagnostic handler installation");
    let builder = setup.find("tauri::Builder").expect("Tauri builder");
    assert!(
        install < builder,
        "capture diagnostics must be routed before capture services can start"
    );
}

#[test]
fn release_builds_cannot_sign_and_publish_requires_a_verified_install() {
    let root = workspace_root();
    let benchmark = fs::read_to_string(root.join(".github/workflows/windows-nightly-benchmark.yml")).unwrap();
    let workload = fs::read_to_string(root.join(".github/workflows/_windows-nightly-benchmark-job.yml")).unwrap();
    assert!(!benchmark.contains("secrets: inherit"));
    assert!(!workload.contains("secrets.TAURI_SIGNING"));
    assert!(workload.contains("signer generate"));
    for channel in ["nightly", "stable"] {
        let workflow = fs::read_to_string(root.join(format!(".github/workflows/{channel}.yml"))).unwrap();
        let build = workflow.split_once("\n  sign:").expect("separate signing job").0;
        for forbidden in ["TAURI_SIGNING_", "release-signing", "id-token", "azure/", "ARTIFACT_SIGNING_"] {
            assert!(!build.contains(forbidden), "{channel} build has {forbidden}");
        }
        assert_eq!(build.matches("cargo tauri build --no-bundle").count(), 2);
        for input in ["regular.exe", "standalone.exe", "notes.md", "worker.exe", "ffmpeg", "archive_name"] {
            assert!(build.contains(input), "missing unsigned input {input}");
        }
        assert!(workflow.contains("needs: [checks, build, sign]"));
        assert!(build.contains("tauri.unsigned.conf.json"));
        assert!(workflow.contains("uses: ./.github/workflows/_sign-release.yml"));
        let sign = workflow
            .split_once("\n  sign:")
            .unwrap()
            .1
            .split_once("\n  publish:")
            .unwrap()
            .0;
        assert!(sign.contains("id-token: write"));
        assert!(!sign.contains("secrets: inherit"));
        for secret in ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"] {
            assert!(
                sign.contains(&format!("{secret}: ${{{{ secrets.{secret} }}}}")),
                "{channel} signing must explicitly route {secret}"
            );
        }
    }
}

#[test]
fn only_a_clean_github_build_supplies_authenticode_inputs() {
    let workflows = workspace_root().join(".github/workflows");
    for channel in ["nightly", "stable"] {
        let workflow = fs::read_to_string(workflows.join(format!("{channel}.yml"))).unwrap();
        let (_, jobs) = workflow.split_once("\n  build:").unwrap();
        let (build, rest) = jobs.split_once("\n  sign:").unwrap();
        assert!(build.contains("runs-on: windows-latest"));
        assert!(!build.contains("rust-cache@") && !build.contains("actions/cache@"));
        assert!(build.contains("steps.unsigned.outputs.artifact-id"));
        assert!(rest.contains("unsigned_id: ${{ needs.build.outputs.unsigned_id }}"));
    }
    let sign = fs::read_to_string(workflows.join("_sign-release.yml")).unwrap();
    assert!(sign.contains("artifact-ids: ${{ inputs.unsigned_id }}"));
    assert!(sign.contains("merge-multiple: true"));
}

#[test]
fn protected_bundling_scopes_credentials_and_verifies_before_updater_signing() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/_sign-release.yml")).unwrap();
    let (sign, install) = workflow.split_once("\n  verify-install:").unwrap();
    assert!(sign.contains("environment: release-signing"));
    assert!(sign.contains("id-token: write"));
    assert!(sign.contains("ref: ${{ github.sha }}"));
    assert!(sign.contains("persist-credentials: false"));
    assert!(!sign.contains("cargo install") && !sign.contains("cargo tauri build"));
    assert!(sign.contains("install-pinned-tauri-cli.ps1"));
    let login = "azure/login@a641126d1b8aa4d1fa005f4f92df94a3a4c4c906 # v3.1.0";
    assert_eq!(sign.matches(login).count(), 2);
    let mut tail = sign;
    for marker in [
        "prepare-release-bundle.ps1", login, "-Variant regular", "az logout",
        login, "-Variant standalone", "az logout", "verify-release-bundle.ps1",
        "TAURI_SIGNING_PRIVATE_KEY: ${{ secrets.", "signer sign", "prepare-nightly-assets.ps1",
        "actions/upload-artifact@",
    ] {
        tail = tail.split_once(marker).unwrap_or_else(|| panic!("missing or misplaced {marker}")).1;
    }
    for step in sign.split("\n      - ") {
        if step.contains("secrets.TAURI_") {
            assert!(step.contains("signer sign") && !step.contains("bundle.ps1"));
        }
    }
    assert!(!sign.contains("-Unsigned"));
    assert!(install.contains("needs: sign"));
    assert!(install.contains("verify-release-install.ps1"));
    for forbidden in ["release-signing", "id-token: write", "secrets.", "azure/"] {
        assert!(!install.contains(forbidden));
    }
}

#[test]
fn installer_verification_checks_extracted_and_installed_files() {
    let root = workspace_root();
    let prepare = fs::read_to_string(root.join("scripts/prepare-release-bundle.ps1")).unwrap();
    for guard in [
        "verify-webview2-runtime.ps1", "-RequirePayload", "verify-ffmpeg-resource.ps1",
        "createUpdaterArtifacts = $false", "sign-bundle-file.ps1", "'%1'",
    ] {
        assert!(prepare.contains(guard), "missing preflight {guard}");
    }
    let verify = fs::read_to_string(root.join("scripts/verify-release-bundle.ps1")).unwrap();
    for guard in [
        "7z.exe", "verify-ffmpeg-resource.ps1", "-ResourceDirectory", "Get-AuthenticodeSignature",
        "Get-FileHash", "-VerifyOnly", "clipline-app.exe", "clipline-plugin-host.exe",
    ] {
        assert!(verify.contains(guard), "missing extraction check {guard}");
    }
    let smoke = fs::read_to_string(root.join("scripts/verify-release-install.ps1")).unwrap();
    for guard in ["'/S'", "uninstall.exe", "clipline-app.exe", "clipline-plugin-host.exe", "-VerifyOnly"] {
        assert!(smoke.contains(guard), "missing install check {guard}");
    }
}

#[test]
fn dependency_and_ci_supply_chain_is_reviewable_and_audited() {
    let root = workspace_root();
    let workflows = root.join(".github/workflows");
    let mut saw_rustsec = false;

    for entry in fs::read_dir(&workflows).expect("read workflows") {
        let path = entry.expect("workflow entry").path();
        if !matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("yml" | "yaml")
        ) {
            continue;
        }
        let workflow = fs::read_to_string(&path).expect("read workflow");
        saw_rustsec |= workflow.contains("rustsec/audit-check@");
        for line in workflow.lines() {
            let Some(spec) = line.trim().trim_start_matches("- ").strip_prefix("uses:") else {
                continue;
            };
            let spec = spec.trim();
            if spec.starts_with("./") {
                continue;
            }
            let (action, revision_and_comment) = spec.split_once('@').unwrap_or_else(|| {
                panic!("remote action lacks revision in {}: {line}", path.display())
            });
            let revision = revision_and_comment
                .split_whitespace()
                .next()
                .expect("action revision");
            assert!(
                revision.len() == 40 && revision.chars().all(|ch| ch.is_ascii_hexdigit()),
                "{action} must use a full commit SHA in {}: {line}",
                path.display()
            );
            assert!(
                line.contains('#'),
                "pinned action needs a readable version comment in {}: {line}",
                path.display()
            );
        }
    }
    assert!(saw_rustsec, "a pinned RustSec audit workflow is required");

    let audit_policy =
        fs::read_to_string(root.join(".cargo/audit.toml")).expect("read audit policy");
    assert!(audit_policy.contains("ignore = []"));
    for requirement in ["owner", "rationale", "expiry", "removal"] {
        assert!(
            audit_policy.to_ascii_lowercase().contains(requirement),
            "audit ignore policy must document {requirement}"
        );
    }

    let dependabot =
        fs::read_to_string(root.join(".github/dependabot.yml")).expect("read Dependabot config");
    assert!(dependabot.contains("package-ecosystem: cargo"));
    assert!(dependabot.contains("package-ecosystem: github-actions"));

    let lock = fs::read_to_string(root.join("Cargo.lock")).expect("read Cargo.lock");
    for (crate_name, minimum, advisories) in [
        ("anyhow", &[1, 0, 103][..], "RUSTSEC-2026-0190"),
        ("quick-xml", &[0, 41, 0][..], "RUSTSEC-2026-0194/0195"),
        ("quinn-proto", &[0, 11, 15][..], "RUSTSEC-2026-0185"),
    ] {
        let packages: Vec<_> = lock
            .split("[[package]]")
            .filter(|package| {
                package
                    .lines()
                    .any(|line| line.trim() == format!("name = \"{crate_name}\""))
            })
            .collect();
        assert!(!packages.is_empty(), "missing locked {crate_name} package");
        for package in packages {
            let version = package
                .lines()
                .find_map(|line| line.trim().strip_prefix("version = \"")?.strip_suffix('"'))
                .expect("package version");
            let parts: Vec<u64> = version
                .split('.')
                .map(|part| part.parse().expect("numeric package version"))
                .collect();
            assert!(
                parts.as_slice() >= minimum,
                "{crate_name} {version} is affected by {advisories}"
            );
        }
    }
}

#[test]
fn dependency_exceptions_and_fixed_runtime_are_owned_and_current() {
    let root = workspace_root();
    let lock = fs::read_to_string(root.join("Cargo.lock")).expect("read Cargo.lock");
    assert!(
        !lock.contains("name = \"audiopus\"") && !lock.contains("name = \"audiopus_sys\""),
        "the unmaintained audiopus binding must not be selected"
    );
    let opus_packages: Vec<_> = lock
        .split("[[package]]")
        .filter(|package| package.contains("name = \"shiguredo_opus\""))
        .collect();
    assert_eq!(opus_packages.len(), 1, "select one maintained Opus binding");
    assert!(
        opus_packages[0].contains("version = \"2026.4.0\"")
            && !opus_packages[0].contains("source = "),
        "use Clipline's reviewed shiguredo_opus 2026.4.0 controlled fork"
    );

    let mut reqwest_lines: Vec<_> = lock
        .split("[[package]]")
        .filter(|package| package.contains("name = \"reqwest\""))
        .map(|package| {
            let version = package
                .lines()
                .find_map(|line| line.trim().strip_prefix("version = \"")?.strip_suffix('"'))
                .expect("reqwest version");
            version.rsplit_once('.').expect("reqwest patch version").0
        })
        .collect();
    reqwest_lines.sort_unstable();
    assert_eq!(
        reqwest_lines,
        ["0.12", "0.13"],
        "only the two reviewed reqwest release lines may be selected"
    );

    let policy: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("docs/dependency-policy.json"))
            .expect("read dependency policy"),
    )
    .expect("valid dependency policy JSON");
    let exception = policy["duplicate_major_exceptions"]
        .as_array()
        .expect("duplicate-major exception array")
        .iter()
        .find(|exception| exception["package"] == "reqwest")
        .expect("reqwest duplicate-major exception");
    assert_eq!(
        exception["allowed_versions"],
        serde_json::json!(["0.12", "0.13"])
    );
    for field in ["owner", "rationale", "review_by", "remove_when"] {
        assert!(
            exception[field]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "reqwest exception requires {field}"
        );
    }
    assert_not_past(
        exception["review_by"].as_str().expect("review date"),
        "reqwest duplicate-major exception",
    );
    let opus_fork = policy["controlled_forks"]
        .as_array()
        .expect("controlled-fork array")
        .iter()
        .find(|fork| fork["package"] == "shiguredo_opus")
        .expect("controlled Opus fork policy");
    for field in ["owner", "rationale", "review_by", "remove_when", "upstream"] {
        assert!(
            opus_fork[field]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "controlled Opus fork requires {field}"
        );
    }
    assert_not_past(
        opus_fork["review_by"].as_str().expect("fork review date"),
        "controlled Opus fork",
    );
    let fork_manifest = fs::read_to_string(root.join("third-party/shiguredo_opus/Cargo.toml"))
        .expect("read controlled Opus manifest");
    let fork_version = fork_manifest
        .lines()
        .find_map(|line| line.trim().strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("controlled Opus fork version");
    assert!(
        opus_fork["upstream"]
            .as_str()
            .is_some_and(|upstream| upstream.ends_with(&format!("/tree/{fork_version}"))),
        "the Opus fork policy must name the upstream release the fork is based on"
    );
    let fork_build = fs::read_to_string(root.join("third-party/shiguredo_opus/build.rs"))
        .expect("read controlled Opus build script");
    for contract in [
        "windows_x86_64",
        "ubuntu-22.04_x86_64",
        "ubuntu-24.04_x86_64",
        "19bac44d8e77d6d6d2930338805c88c0fd9346ff959ee2f9644cb66dcbd0ec72",
        "opus.lib",
        "no reviewed prebuilt Opus hash",
        "--retry-all-errors",
    ] {
        assert!(
            fork_build.contains(contract),
            "Opus fork must retain {contract}"
        );
    }
    assert!(root.join("third-party/shiguredo_opus/LICENSE").is_file());
    assert!(root
        .join("third-party/shiguredo_opus/CLIPLINE-PATCHES.md")
        .is_file());

    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("apps/clipline-app/webview2-fixed-runtime.json"))
            .expect("read WebView2 runtime manifest"),
    )
    .expect("valid WebView2 runtime manifest JSON");
    let version = manifest["version"].as_str().expect("runtime version");
    let architecture = manifest["architecture"]
        .as_str()
        .expect("runtime architecture");
    assert_eq!(architecture, "x64");
    assert_not_past(
        manifest["review_due_on"]
            .as_str()
            .expect("runtime review due date"),
        "WebView2 Fixed Version runtime review",
    );
    assert_eq!(manifest["max_review_age_days"], 30);
    assert!(manifest["source_url"]
        .as_str()
        .is_some_and(|url| url.starts_with("https://developer.microsoft.com/")));

    assert_eq!(
        manifest["archive_name"],
        format!("Microsoft.WebView2.FixedVersionRuntime.{version}.{architecture}.cab")
    );

    // Tauri resolves `fixedRuntime.path` against the executable's folder at
    // run time, so this short relative path is also the deployed folder. A
    // long runtime path crashes the sandboxed GPU process on some drivers.
    let config_text =
        fs::read_to_string(root.join("apps/clipline-app/tauri.standalone.conf.json"))
            .expect("read standalone config");
    let config: serde_json::Value =
        serde_json::from_str(&config_text).expect("valid standalone config JSON");
    assert_eq!(
        config.pointer("/bundle/windows/webviewInstallMode"),
        Some(&serde_json::json!({ "type": "fixedRuntime", "path": "wv2", "silent": null }))
    );
    assert!(config["bundle"]["resources"]
        .as_array()
        .expect("standalone resources")
        .contains(&serde_json::json!("wv2/**/*")));
    assert!(
        !config_text.contains("FixedVersionRuntime") && !config_text.contains("webview2-fixed"),
        "the deployed runtime folder must stay short and unversioned"
    );

    let verifier = fs::read_to_string(root.join("scripts/verify-webview2-runtime.ps1"))
        .expect("read WebView2 runtime verifier");
    for contract in [
        "review_due_on",
        "tauri.standalone.conf.json",
        "Test-Path",
        "RequirePayload",
        "msedgewebview2.exe",
        "'wv2'",
        "VersionInfo.FileVersion",
    ] {
        assert!(
            verifier.contains(contract),
            "runtime verifier must enforce {contract}"
        );
    }
    let stager = fs::read_to_string(root.join("scripts/stage-webview2-runtime.ps1"))
        .expect("read WebView2 runtime stager");
    assert!(stager.contains("'wv2'") && !stager.contains("webview2-fixed'"));
}

#[test]
fn locked_dependencies_avoid_known_vulnerable_releases() {
    // The release that fixes every listed advisory for each crate: the highest
    // `patched` floor among them. `.cargo/audit.toml` keeps `ignore = []`, so
    // these stay fixed, not ignored.
    const PATCHED: &[(&str, &str, &str)] = &[
        ("rustls", "0.23.46", "RUSTSEC-2026-0346..0349"),
        ("rustls-webpki", "0.103.16", "RUSTSEC-2026-0382"),
        ("webpki-roots", "1.0.10", "RUSTSEC-2026-0381"),
        ("webpki-root-certs", "1.0.10", "RUSTSEC-2026-0383"),
        // 0339, 0341 and 0342 are fixed in 0.11.17; 0338 and 0340 need 0.11.18.
        ("quinn-proto", "0.11.18", "RUSTSEC-2026-0338..0342"),
        ("zip", "9.0.0", "RUSTSEC-2026-0367..0369"),
    ];
    // Advisory ranges can leave prerelease gaps (rustls-webpki 0.104.0-alpha.1
    // through alpha.7 stay vulnerable), so a prerelease of a listed crate is
    // rejected outright instead of being ranked against the floor.
    fn release(version: &str) -> Option<Vec<u64>> {
        let version = version.split_once('+').map_or(version, |(core, _)| core);
        (!version.contains('-')).then(|| {
            version
                .split('.')
                .map(|part| part.parse().expect("numeric version component"))
                .collect()
        })
    }
    assert_eq!(release("0.23.46+build.5"), Some(vec![0, 23, 46]));
    assert_eq!(release("0.104.0-alpha.8"), None);
    let lock = fs::read_to_string(workspace_root().join("Cargo.lock")).expect("read Cargo.lock");
    let mut vulnerable = Vec::new();
    for package in lock.split("[[package]]") {
        let field = |key: &str| {
            package.lines().find_map(|line| {
                line.trim()
                    .strip_prefix(key)?
                    .strip_prefix(" = \"")?
                    .strip_suffix('"')
            })
        };
        let (Some(name), Some(version)) = (field("name"), field("version")) else {
            continue;
        };
        if let Some((_, patched, advisory)) =
            PATCHED.iter().find(|(crate_name, ..)| *crate_name == name)
        {
            if release(version).is_none_or(|version| version < release(patched).unwrap()) {
                vulnerable.push(format!("{name} {version} ({advisory}, fixed in {patched})"));
            }
        }
    }
    assert!(
        vulnerable.is_empty(),
        "Cargo.lock selects releases with known advisories: {vulnerable:?}"
    );
}

#[test]
fn ffmpeg_release_staging_is_pinned_allowlisted_and_attributed() {
    let root = workspace_root();
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("apps/clipline-app/ffmpeg-runtime.json"))
            .expect("read FFmpeg runtime manifest"),
    )
    .expect("valid FFmpeg runtime manifest JSON");

    assert_eq!(manifest["schema_version"].as_u64(), Some(1));
    let release_tag = manifest["release_tag"].as_str().expect("release tag");
    let archive_name = manifest["archive_name"].as_str().expect("archive name");
    let archive_url = manifest["archive_url"].as_str().expect("archive URL");
    let archive_sha = manifest["archive_sha256"]
        .as_str()
        .expect("archive SHA-256");
    let repo = "https://github.com/Clipline-CC/clipline/releases";
    assert_eq!(manifest["provider"], "Clipline-CC/clipline (re-signed BtbN/FFmpeg-Builds)");
    assert!(release_tag.strip_prefix("ffmpeg-runtime-").is_some_and(|n| {
        !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit())
    }));
    assert!(archive_name.ends_with("win64-lgpl-shared-8.1.zip"));
    assert_eq!(archive_url, format!("{repo}/download/{release_tag}/{archive_name}"));
    assert_eq!(manifest["source_offer_url"], format!("{repo}/tag/{release_tag}"));
    assert!(
        archive_sha.len() == 64 && archive_sha.chars().all(|ch| ch.is_ascii_hexdigit()),
        "FFmpeg archive requires an exact SHA-256"
    );
    assert!(manifest["version_line"]
        .as_str()
        .is_some_and(|line| line.starts_with("ffmpeg version n8.1.")));
    let forbidden_configuration = manifest["forbidden_configuration"]
        .as_array()
        .expect("forbidden FFmpeg configuration");
    for forbidden in [
        "--enable-gpl",
        "--enable-nonfree",
        "--enable-libx264",
        "--enable-libx265",
    ] {
        assert!(
            forbidden_configuration
                .iter()
                .any(|value| value.as_str() == Some(forbidden)),
            "FFmpeg manifest must reject {forbidden}"
        );
    }

    let files = manifest["allowed_files"]
        .as_array()
        .expect("FFmpeg file allowlist");
    let staged_names: Vec<_> = files
        .iter()
        .map(|file| file["staged_name"].as_str().expect("staged file name"))
        .collect();
    assert_eq!(
        staged_names,
        [
            "LICENSE.txt",
            "ffmpeg.exe",
            "avcodec-62.dll",
            "avdevice-62.dll",
            "avfilter-11.dll",
            "avformat-62.dll",
            "avutil-60.dll",
            "swresample-6.dll",
            "swscale-9.dll",
        ]
    );
    let mut unique_names = staged_names.clone();
    unique_names.sort_unstable();
    unique_names.dedup();
    assert_eq!(unique_names.len(), staged_names.len());
    for file in files {
        let archive_path = file["archive_path"].as_str().expect("archive path");
        let sha = file["sha256"].as_str().expect("file SHA-256");
        assert!(
            !archive_path.starts_with('/')
                && !archive_path.starts_with('\\')
                && !archive_path.contains("..")
        );
        assert!(file["size"].as_u64().is_some_and(|size| size > 0));
        assert!(sha.len() == 64 && sha.chars().all(|ch| ch.is_ascii_hexdigit()));
    }
    assert!(!staged_names.contains(&"ffplay.exe"));
    assert!(!staged_names.contains(&"ffprobe.exe"));

    let script = fs::read_to_string(root.join("scripts/stage-ffmpeg-resource.ps1"))
        .expect("read FFmpeg staging script");
    for contract in [
        "Get-FileHash",
        "OpenRead",
        "allowed_files",
        "PROVENANCE.json",
        "version_line",
        "forbidden_configuration",
        "manifest.schema_version",
        "Move-Item",
    ] {
        assert!(
            script.contains(contract),
            "FFmpeg staging must enforce {contract}"
        );
    }
    assert!(!script.contains("$SourceDir"));

    let verifier = fs::read_to_string(root.join("scripts/verify-ffmpeg-resource.ps1"))
        .expect("read staged FFmpeg verifier");
    for contract in [
        "allowed_files",
        "PROVENANCE.json",
        "manifest_sha256",
        "[System.Security.Cryptography.SHA256]::Create()",
        "[System.IO.File]::OpenRead",
        "version_line",
        "required_configuration",
        "forbidden_configuration",
        "manifest.schema_version",
        "Unexpected FFmpeg resource entries",
        "sign-authenticode.ps1",
        "-VerifyOnly",
    ] {
        assert!(
            verifier.contains(contract),
            "offline FFmpeg resource verification must enforce {contract}"
        );
    }
    assert!(
        !verifier.contains("Get-FileHash"),
        "the legacy Windows PowerShell preflight must not depend on module-provided Get-FileHash"
    );
    assert!(
        !verifier.contains("Invoke-WebRequest"),
        "the release-bundle preflight must stay offline"
    );

    let tauri_text = fs::read_to_string(root.join("apps/clipline-app/tauri.conf.json"))
        .expect("read Tauri config");
    assert_eq!(
        tauri_text.matches("\"ffmpeg/\"").count(),
        0,
        "regular installer must not embed ffmpeg/ after on-demand runtime"
    );
    let tauri: serde_json::Value =
        serde_json::from_str(&tauri_text).expect("valid Tauri configuration");
    assert!(
        tauri.pointer("/build/beforeBundleCommand").is_none(),
        "regular SKU must not run verify-ffmpeg-resource as beforeBundleCommand"
    );
    let standalone_text =
        fs::read_to_string(root.join("apps/clipline-app/tauri.standalone.conf.json"))
            .expect("read standalone Tauri config");
    assert!(
        standalone_text.contains("\"ffmpeg/\""),
        "standalone/offline SKU may still bundle the verified ffmpeg resource"
    );
    let standalone: serde_json::Value =
        serde_json::from_str(&standalone_text).expect("valid standalone Tauri config");
    assert_eq!(
        standalone.pointer("/build/beforeBundleCommand/script").and_then(|value| value.as_str()),
        Some("%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\\verify-ffmpeg-resource.ps1"),
        "standalone/offline SKU must verify its bundled FFmpeg payload before bundling"
    );
    assert_eq!(
        standalone
            .pointer("/build/beforeBundleCommand/cwd")
            .and_then(|value| value.as_str()),
        Some("../.."),
        "standalone FFmpeg preflight must run from the workspace root"
    );
    let release = fs::read_to_string(root.join("docs/release.workflow.yml"))
        .expect("read release workflow template");
    let stage_position = release
        .find(r".\scripts\stage-ffmpeg-resource.ps1")
        .expect("release workflow must stage the pinned FFmpeg runtime");
    let build_position = release
        .find("run: cargo tauri build")
        .expect("release workflow must build the Tauri app");
    assert!(
        stage_position < build_position,
        "release workflow must stage/verify FFmpeg before building SKUs that still bundle it"
    );
    let readme = fs::read_to_string(root.join("apps/clipline-app/ffmpeg/README.md"))
        .expect("read bundled FFmpeg notice");
    assert!(readme.contains("LGPL") && readme.contains("replace"));
    let notices =
        fs::read_to_string(root.join("THIRD-PARTY-NOTICES.md")).expect("read third-party notices");
    for notice in [&readme, &notices] {
        assert!(notice.contains("CLIPLINE_FFMPEG"));
        assert!(notice.contains(manifest["source_offer_url"].as_str().unwrap()));
    }
    for provenance in [release_tag, "ce3c09c101", "PROVENANCE.json", "LGPL v3"] {
        assert!(
            notices.contains(provenance),
            "FFmpeg notice must retain {provenance}"
        );
    }
}

#[test]
fn divergence_prone_paths_keep_single_production_owners() {
    let root = workspace_root();
    let game_discovery = fs::read_to_string(root.join("apps/clipline-app/src/game_discovery.rs"))
        .expect("read game discovery source");
    assert!(
        !game_discovery.contains("#![allow(dead_code)]"),
        "game discovery must expose real dead-code drift to the compiler"
    );

    let commands = fs::read_to_string(root.join("apps/clipline-app/src/app/commands.rs"))
        .expect("read folder-picker owner");
    assert_eq!(
        commands.matches("rfd::FileDialog::new()").count(),
        1,
        "folder pickers must share one dialog construction path"
    );
    let app = read_source_tree(&root, "app.rs", "app");
    assert!(app.matches("choose_folder_dialog(").count() >= 3);

    let service = read_source_tree(&root, "service.rs", "service");
    assert!(!service.contains("to_string().contains(\"timed out\")"));
    let ffmpeg = fs::read_to_string(root.join("crates/clipline-capture/src/ffmpeg_encoder.rs"))
        .expect("read FFmpeg source");
    assert!(!ffmpeg.contains("let _ = codec"));
    let walker = fs::read_to_string(root.join("crates/clipline-mp4/src/walker.rs"))
        .expect("read MP4 walker");
    let mp4 = root.join("crates/clipline-mp4/src");
    let trim_files: Vec<_> = {
        let mut entries: Vec<_> = fs::read_dir(mp4.join("trim"))
            .expect("read trim dir")
            .map(|entry| entry.expect("dir entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
            .collect();
        entries.sort();
        entries
    };
    let mut trim = String::new();
    for path in &trim_files {
        let source = fs::read_to_string(path).unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        let production = source.split_once("mod tests {").map(|(head, _)| head).unwrap_or(&source);
        trim.push_str(production);
        trim.push('\n');
    }
    assert!(walker.contains("decode_box_header("));
    assert!(trim.matches("decode_box_header(").count() >= 2);
    assert!(!walker.contains("size32 == 1"));
    assert!(!trim.contains("size32 == 1"));
    let mut writer_production = String::new();
    for facade in ["writer/mod.rs", "writer/track_state.rs"] {
        let source = fs::read_to_string(mp4.join(facade)).unwrap_or_else(|err| panic!("read {facade}: {err}"));
        let production = source.split_once("mod tests {").map(|(head, _)| head).unwrap_or(&source);
        writer_production.push_str(production);
        writer_production.push('\n');
    }
    assert_eq!(
        writer_production
            .matches("state.record_sample(sample)?;")
            .count(),
        1,
        "all fragment transports must share one metadata commit path"
    );
    assert_eq!(
        writer_production.matches("fn record_sample(").count(),
        1,
        "sample-table accounting must remain centralized"
    );
}

#[test]
fn large_application_surfaces_delegate_to_named_domain_owners() {
    let root = workspace_root();
    let app =
        fs::read_to_string(root.join("apps/clipline-app/src/app.rs")).expect("read app shell");
    let service = fs::read_to_string(root.join("apps/clipline-app/src/service.rs"))
        .expect("read service shell");
    let library = fs::read_to_string(root.join("apps/clipline-app/src/library.rs"))
        .expect("read library shell");
    let cloud =
        fs::read_to_string(root.join("apps/clipline-app/src/cloud.rs")).expect("read cloud shell");

    for relative in [
        "apps/clipline-app/src/app/diagnostics.rs",
        "apps/clipline-app/src/app/support.rs",
        "apps/clipline-app/src/service/media_root.rs",
        "apps/clipline-app/src/library/naming.rs",
        "apps/clipline-app/src/cloud/cache_identity.rs",
    ] {
        assert!(
            root.join(relative).is_file(),
            "missing domain owner {relative}"
        );
    }
    assert!(
        app.contains("mod diagnostics;")
            && app.contains("mod support;")
            && !app.contains("struct RollingFileWriter")
    );
    assert!(
        service.contains("mod media_root;") && !service.contains("static MEDIA_ROOT_PROBE_COUNTER")
    );
    assert!(library.contains("mod naming;") && !library.contains("fn normalized_clip_file_name("));
    assert!(
        cloud.contains("mod cache_identity;")
            && !cloud.contains("fn validate_cloud_cache_component")
    );

    let presentation = fs::read_to_string(root.join("apps/clipline-app/ui/presentation-core.js"))
        .expect("read presentation core");
    let bootstrap = fs::read_to_string(root.join("apps/clipline-app/ui/bootstrap.mjs"))
        .expect("read module bootstrap");
    let index = fs::read_to_string(root.join("apps/clipline-app/ui/index.html"))
        .expect("read renderer markup");
    assert!(presentation.contains("Object.freeze({"));
    assert!(bootstrap.contains("import { PresentationCore }"));
    assert!(
        bootstrap.contains("import { PlayerCore }") && bootstrap.contains("import { CloudCore }")
    );
    assert!(index.contains("<script type=\"module\" src=\"bootstrap.mjs\"></script>"));
}

#[test]
fn private_reports_have_one_immutable_official_destination() {
    let root = workspace_root();
    let build =
        fs::read_to_string(root.join("apps/clipline-app/build.rs")).expect("read app build script");
    let support = fs::read_to_string(root.join("apps/clipline-app/src/app/support.rs"))
        .expect("read Support implementation");
    let release = fs::read_to_string(root.join("docs/release.workflow.yml"))
        .expect("read release workflow template");
    let endpoint = "https://support.dain.cafe/api/v1/reports";

    assert!(build.contains(endpoint));
    assert!(build.contains("OFFICIAL_BUG_REPORT_ENDPOINT"));
    assert!(build.contains("cargo:rustc-env=CLIPLINE_BUG_REPORT_ENDPOINT"));
    assert!(
        !support.contains(".join(\"api/v1/reports\")"),
        "the configured value is already the complete intake URL"
    );
    assert!(release.contains(&format!("CLIPLINE_BUG_REPORT_ENDPOINT: {endpoint}")));
    assert!(
        !release.contains("vars.CLIPLINE_BUG_REPORT_ENDPOINT"),
        "release builds must not redirect private reports through a mutable repository variable"
    );
}

#[test]
fn nightly_tags_publish_both_verified_updater_variants_transactionally() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/nightly.yml"))
        .expect("read active Nightly workflow");
    let webview_manifest =
        fs::read_to_string(root.join("apps/clipline-app/webview2-fixed-runtime.json"))
            .expect("read WebView2 release-input manifest");

    for contract in [
        "nightly-v*",
        "contents: read",
        "contents: write",
        "cancel-in-progress: false",
        "cargo test --workspace",
        "cargo clippy --workspace --all-targets -- -D warnings",
        "save-if: false",
        "scripts\\install-pinned-tauri-cli.ps1",
        "scripts\\stage-webview2-runtime.ps1",
        "scripts\\stage-plugin-host.ps1",
        "scripts\\verify-plugin-host.ps1",
        "scripts\\stage-ffmpeg-resource.ps1",
        "cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.standalone.conf.json",
        "scripts\\prepare-nightly-assets.ps1",
        "uses: ./.github/workflows/_sign-release.yml",
        "nightly-staging-",
        "gh release edit",
        "--tag nightly",
        "gh release download nightly",
    ] {
        assert!(
            workflow.contains(contract),
            "Nightly workflow is missing contract: {contract}"
        );
    }

    assert!(
        !workflow.contains("cargo install tauri-cli"),
        "Nightly must use the verified pinned Tauri CLI binary instead of compiling it"
    );
    assert!(
        !workflow.contains("benchmark-windows-nightly"),
        "Nightly must own its tooling; benchmark harness scripts are benchmark-only"
    );

    let regular_build = workflow
        .find("cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.unsigned.conf.json\n")
        .expect("regular Tauri build");
    let ffmpeg_stage = workflow
        .find("scripts\\stage-ffmpeg-resource.ps1")
        .expect("standalone FFmpeg stage");
    let standalone_build = workflow
        .find("cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.standalone.conf.json")
        .expect("standalone Tauri build");
    assert!(
        regular_build < ffmpeg_stage && ffmpeg_stage < standalone_build,
        "stage FFmpeg after saving the regular executable"
    );
    let worker_stage = workflow.find("scripts\\stage-plugin-host.ps1").expect("plugin worker stage");
    let worker_verify = workflow.find("scripts\\verify-plugin-host.ps1").expect("plugin worker verify");
    assert!(
        worker_stage < worker_verify && worker_verify < regular_build,
        "the plugin worker must be staged and verified before either installer is built"
    );

    for field in [
        "archive_name",
        "archive_url",
        "archive_size",
        "archive_sha256",
    ] {
        assert!(
            webview_manifest.contains(&format!("\"{field}\"")),
            "WebView2 release input must pin {field}"
        );
    }
}

#[test]
fn windows_ci_stages_and_verifies_the_plugin_worker_sidecar() {
    let workflow = fs::read_to_string(workspace_root().join(".github/workflows/ci.yml"))
        .expect("read CI workflow");
    let stage = workflow
        .find("scripts\\stage-plugin-host.ps1")
        .expect("Windows CI must stage the plugin worker sidecar");
    let verify = workflow
        .find("scripts\\verify-plugin-host.ps1")
        .expect("Windows CI must smoke-test the staged plugin worker");
    assert!(stage < verify, "verify must run after staging");
    let step_start = workflow[..stage].rfind("- name:").expect("step name");
    assert!(
        workflow[step_start..stage].contains("if: runner.os == 'Windows'"),
        "plugin worker staging is Windows-only"
    );
}

#[test]
fn windows_nightly_benchmark_splits_compilation_and_bundling_without_release_credentials() {
    let root = workspace_root();
    let dispatcher =
        fs::read_to_string(root.join(".github/workflows/windows-nightly-benchmark.yml"))
            .expect("read Windows Nightly benchmark dispatcher");
    let workload =
        fs::read_to_string(root.join(".github/workflows/_windows-nightly-benchmark-job.yml"))
            .expect("read reusable Windows Nightly benchmark workload");
    let harness = fs::read_to_string(root.join("scripts/benchmark-windows-nightly.ps1"))
        .expect("read Windows Nightly benchmark harness");

    for contract in [
        "CI_BENCH_GITHUB_WINDOWS_RUNNER",
        "CI_BENCH_NAMESPACE_WINDOWS_RUNNER",
        "CI_BENCH_DEPOT_WINDOWS_RUNNER",
        "CI_BENCH_BLACKSMITH_WINDOWS_RUNNER",
        "windows-latest",
        "cache_strategy",
        "cache_epoch",
        "expected_cache",
        "repetition",
        "benchmark_parallel_checks",
        "$_.conclusion -ne 'skipped'",
    ] {
        assert!(
            dispatcher.contains(contract),
            "benchmark dispatcher is missing contract: {contract}"
        );
    }

    for contract in [
        "ref: ${{ inputs.commit }}",
        "cargo test --workspace",
        "cargo clippy --workspace --all-targets -- -D warnings",
        "cargo install tauri-cli --version 2.11.2 --locked",
        "cargo tauri build --no-bundle --config tauri.plugin-host.conf.json\n",
        "cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.standalone.conf.json\n",
        "scripts\\verify-webview2-runtime.ps1",
        "scripts\\stage-webview2-runtime.ps1",
        "scripts\\stage-ffmpeg-resource.ps1",
        "scripts\\verify-ffmpeg-resource.ps1",
        "scripts\\prepare-nightly-assets.ps1",
        "signer generate",
        "Swatinem/rust-cache@d1527c8f67ef9af357290475d4af4b0fab8f12e0",
        "mozilla-actions/sccache-action@fc920bf0ec8de6ee65d409111f7ec508035751ba",
        "compression = 'zlib'",
        "scripts\\stage-plugin-host.ps1",
        "scripts\\verify-plugin-host.ps1",
        "@('tauri', 'build', '--no-bundle', '--config', 'tauri.plugin-host.conf.json')",
        "@('tauri', 'build', '--no-bundle', '--config', 'tauri.plugin-host.conf.json', '--config', 'tauri.standalone.conf.json')",
        "'--config',\n              'tauri.plugin-host.conf.json',",
        "payloads_identical",
        "compression-level: 0",
    ] {
        assert!(
            workload.contains(contract),
            "benchmark workload is missing release contract: {contract}"
        );
    }

    assert!(!workload.contains("id-token") && !workload.contains("azure/"));
    assert_eq!(workload.matches("@('tauri', 'bundle',").count(), 2);
    assert!(harness.contains("Win32_Processor"));
    assert!(harness.contains("Get-PhysicalDisk"));
    assert!(harness.contains("makensis"));
    assert!(harness.contains("TotalProcessorTime"));
    assert!(harness.contains("$env:GITHUB_STEP_SUMMARY"));
    assert!(harness.contains("install-pinned-tauri-cli.ps1"));

    let installer = fs::read_to_string(root.join("scripts/install-pinned-tauri-cli.ps1"))
        .expect("read pinned Tauri CLI installer");
    for pin in [
        "7414116",
        "b6844470bcbf1da6e5dbf01990ae317d4d7969171628bb8badbdbff2e3d06d23",
    ] {
        assert!(installer.contains(pin), "Tauri CLI installer must pin {pin}");
    }
}

#[test]
fn nightly_release_notes_fallback_clears_native_exit_code() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/nightly.yml"))
        .expect("read active Nightly workflow");
    let runbook = fs::read_to_string(root.join("docs/release-updates.md"))
        .expect("read Nightly release runbook");

    let jobs = workflow
        .split_once("jobs:")
        .expect("Nightly jobs")
        .1;
    let build_job = jobs
        .split_once("\n  publish:")
        .map(|(build, _)| build)
        .unwrap_or(jobs);
    assert!(
        !build_job.contains("contents: write"),
        "Nightly build job must stay read-only"
    );
    assert!(
        workflow.contains("permissions:\n  contents: read")
            || build_job.contains("contents: read"),
        "Nightly build remains contents: read; do not grant write just for generate-notes"
    );

    let notes_step = workflow
        .find("Generate release notes")
        .expect("release notes step");
    let prepare = workflow[notes_step..]
        .find("Upload unsigned bundle inputs")
        .expect("upload inputs after release notes")
        + notes_step;
    let notes_block = &workflow[notes_step..prepare];
    assert!(
        notes_block.contains("releases/generate-notes"),
        "release notes step must attempt generate-notes"
    );
    assert!(
        notes_block.contains("Automated Nightly build from the latest develop changes."),
        "release notes step must keep the generate-notes fallback"
    );
    assert!(
        notes_block.contains("$global:LASTEXITCODE = 0"),
        "optional generate-notes failures must clear the native exit status before uploading inputs"
    );

    assert!(
        !runbook.contains("nightly-v0.1.48"),
        "release runbook must not hardcode a stale nightly tag example"
    );
    assert!(
        runbook.contains("apps/clipline-app/tauri.conf.json")
            && runbook.contains("nightly-v$version"),
        "release runbook tag example must be parameterized from the Tauri version"
    );
}


#[test]
fn nightly_publish_job_sets_gh_repo_without_checkout() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/nightly.yml"))
        .expect("read active Nightly workflow");

    let publish_job = workflow
        .split_once("\n  publish:")
        .map(|(_, rest)| rest)
        .expect("Nightly publish job");
    let publish_header = publish_job
        .split("steps:")
        .next()
        .expect("publish job header");

    assert!(
        !publish_header.contains("actions/checkout@"),
        "publish remains artifact-only; do not require a checkout just to satisfy gh"
    );
    assert!(
        publish_header.contains("GH_REPO: ${{ github.repository }}")
            || publish_job.contains("GH_REPO: ${{ github.repository }}"),
        "publish job must set GH_REPO so gh release commands work without a local .git directory"
    );
    assert!(
        publish_job.contains("gh release create")
            && publish_job.contains("gh release edit")
            && publish_job.contains("gh release download nightly"),
        "publish job must retain the draft-create, promote, and public-verify transaction"
    );
}


#[test]
fn stable_tags_publish_both_verified_updater_variants_transactionally() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/stable.yml"))
        .expect("read active Stable workflow");
    let prepare = fs::read_to_string(root.join("scripts/prepare-nightly-assets.ps1"))
        .expect("read release asset script");

    for contract in [
        "\"v*\"",
        "contents: read",
        "contents: write",
        "cancel-in-progress: false",
        "cargo test --workspace",
        "cargo clippy --workspace --all-targets -- -D warnings",
        "scripts\\stage-webview2-runtime.ps1",
        "scripts\\stage-plugin-host.ps1",
        "scripts\\verify-plugin-host.ps1",
        "scripts\\stage-ffmpeg-resource.ps1",
        "cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.standalone.conf.json",
        "scripts\\prepare-nightly-assets.ps1",
        "-Channel Stable",
        "uses: ./.github/workflows/_sign-release.yml",
        "origin/main",
        "gh release create",
        "gh release edit",
        "--latest",
        "releases/latest/download/latest.json",
    ] {
        assert!(
            workflow.contains(contract),
            "Stable workflow is missing contract: {contract}"
        );
    }

    assert!(
        !workflow.contains("nightly-staging-"),
        "Stable must not use the rolling Nightly staging tag"
    );
    assert!(
        !workflow.contains("--prerelease"),
        "Stable GitHub releases must not be prereleases"
    );
    assert!(
        !workflow.contains("origin/develop"),
        "Stable tags are published from main, not develop"
    );

    let regular_build = workflow
        .find("cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.unsigned.conf.json\n")
        .expect("regular Tauri build");
    let ffmpeg_stage = workflow
        .find("scripts\\stage-ffmpeg-resource.ps1")
        .expect("standalone FFmpeg stage");
    let standalone_build = workflow
        .find("cargo tauri build --no-bundle --config tauri.plugin-host.conf.json --config tauri.standalone.conf.json")
        .expect("standalone Tauri build");
    assert!(
        regular_build < ffmpeg_stage && ffmpeg_stage < standalone_build,
        "stage FFmpeg after saving the regular executable"
    );
    let worker_stage = workflow.find("scripts\\stage-plugin-host.ps1").expect("plugin worker stage");
    let worker_verify = workflow.find("scripts\\verify-plugin-host.ps1").expect("plugin worker verify");
    assert!(
        worker_stage < worker_verify && worker_verify < regular_build,
        "the plugin worker must be staged and verified before either installer is built"
    );

    assert!(
        prepare.contains("ValidateSet('Nightly', 'Stable')")
            && prepare.contains("v$version")
            && prepare.contains("releases/download/$assetTag/"),
        "asset script must emit versioned Stable download URLs"
    );
}

#[test]
fn stable_release_notes_fallback_clears_native_exit_code() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/stable.yml"))
        .expect("read active Stable workflow");
    let runbook = fs::read_to_string(root.join("docs/release-updates.md"))
        .expect("read release runbook");

    let jobs = workflow.split_once("jobs:").expect("Stable jobs").1;
    let build_job = jobs
        .split_once("\n  publish:")
        .map(|(build, _)| build)
        .unwrap_or(jobs);
    assert!(
        !build_job.contains("contents: write"),
        "Stable build job must stay read-only"
    );
    assert!(
        !build_job.contains("gh release delete"),
        "read-only Stable build must not delete GitHub releases"
    );
    assert!(
        workflow.contains("permissions:\n  contents: read") || build_job.contains("contents: read"),
        "Stable build remains contents: read; do not grant write just for generate-notes"
    );

    let notes_step = workflow
        .find("Generate release notes")
        .expect("release notes step");
    let prepare = workflow[notes_step..]
        .find("Upload unsigned bundle inputs")
        .expect("upload inputs after release notes")
        + notes_step;
    let notes_block = &workflow[notes_step..prepare];
    assert!(
        notes_block.contains("releases/generate-notes"),
        "release notes step must attempt generate-notes"
    );
    assert!(
        notes_block.contains("Automated Stable build from the latest main changes."),
        "release notes step must keep the generate-notes fallback"
    );
    assert!(
        notes_block.contains("$global:LASTEXITCODE = 0"),
        "optional generate-notes failures must clear the native exit status before uploading inputs"
    );

    assert!(
        runbook.contains("v$version") && runbook.contains("STABLE_CHANNEL_ENABLED"),
        "release runbook must document the Stable tag and channel gate"
    );
}

#[test]
fn stable_publish_job_sets_gh_repo_without_checkout() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/stable.yml"))
        .expect("read active Stable workflow");

    let publish_job = workflow
        .split_once("\n  publish:")
        .map(|(_, rest)| rest)
        .expect("Stable publish job");
    let publish_header = publish_job
        .split("steps:")
        .next()
        .expect("publish job header");

    assert!(
        !publish_header.contains("actions/checkout@"),
        "publish remains artifact-only; do not require a checkout just to satisfy gh"
    );
    assert!(
        publish_header.contains("GH_REPO: ${{ github.repository }}")
            || publish_job.contains("GH_REPO: ${{ github.repository }}"),
        "publish job must set GH_REPO so gh release commands work without a local .git directory"
    );
    assert!(
        publish_job.contains("gh release create")
            && publish_job.contains("gh release edit")
            && publish_job.contains("gh release download $env:GITHUB_REF_NAME")
            && publish_job.contains("releases/latest/download/latest.json"),
        "publish job must retain the draft-create, publish, and public-verify transaction"
    );
}


#[test]
fn stable_already_published_rerun_still_verifies_public_assets() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/stable.yml"))
        .expect("read active Stable workflow");

    assert!(
        workflow.contains("already_published=true"),
        "Stable must detect an already-published tag"
    );

    let publish_job = workflow
        .split_once("\n  publish:")
        .map(|(_, rest)| rest)
        .expect("Stable publish job");
    let publish_header = publish_job
        .split("steps:")
        .next()
        .expect("publish job header");
    assert!(
        publish_header.contains("already_published != 'true'"),
        "full publish remains skipped when the tag is already a non-prerelease"
    );

    let verify_marker = workflow
        .find("already_published == 'true'")
        .expect("already-published rerun must keep a verification job");
    let verify_block = &workflow[verify_marker..];
    assert!(
        verify_block.contains("gh release download")
            && verify_block.contains("releases/latest/download/latest.json")
            && (verify_block.contains("exactly seven assets")
                || verify_block.contains("Count -ne 7")),
        "already-published rerun must still check the seven public assets and latest manifest"
    );
    assert!(
        verify_block.contains("GH_REPO: ${{ github.repository }}"),
        "verification without checkout still needs GH_REPO"
    );
}

#[test]
fn release_workflows_bake_matching_update_channel_defaults() {
    let root = workspace_root();
    for (workflow_name, channel) in [
        (".github/workflows/nightly.yml", "nightly"),
        (".github/workflows/stable.yml", "stable"),
    ] {
        let workflow = fs::read_to_string(root.join(workflow_name))
            .unwrap_or_else(|e| panic!("read {workflow_name}: {e}"));
        let baked = format!("CLIPLINE_DEFAULT_UPDATE_CHANNEL: {channel}");
        let build_steps: Vec<&str> = workflow
            .split("\n      - name: ")
            .skip(1)
            .filter(|step| step.contains("cargo tauri build"))
            .collect();
        assert_eq!(
            build_steps.len(),
            2,
            "{workflow_name} must have exactly the regular and standalone installer build steps"
        );
        for step in build_steps {
            assert!(
                step.contains(&baked),
                "build step '{}' must bake the {channel} channel default in {workflow_name}",
                step.lines().next().unwrap_or_default()
            );
            assert!(
                step.contains("CLIPLINE_BUG_REPORT_ENDPOINT: https://support.dain.cafe/api/v1/reports"),
                "build step '{}' must keep the official bug report endpoint env",
                step.lines().next().unwrap_or_default()
            );
        }
    }
}

#[test]
fn authenticode_signing_has_one_pinned_timestamped_and_verified_entry_point() {
    let root = workspace_root();
    let script = fs::read_to_string(root.join("scripts/sign-authenticode.ps1"))
        .expect("one Authenticode signing entry point");

    // Tools come from nuget.org at reviewed versions, by package and file hash.
    for pin in [
        "'10.0.26100.4188'",
        "180deb372659029864c10a0c04787833234d64aacd1d2c0661d2c00295d8e022",
        "0e2896a643540cad3b7078c796c2135911d224f3e76a8284b71673d621220921",
        "'1.0.128'",
        "74bd7d27e6ce1051409c38d9b46bc8df0400ecd643d51ffbf2ac00869061e40b",
        "2d4c1bbc87467b3ac25bbc49df58cc8b36a0f92b3e21aa98bbbad08a4d7c98ba",
        "1d94ffa09144d9d6d9789d135a772e62356fb89e946af72a6e7f7c7aaebc070c",
        "https://api.nuget.org/v3-flatcontainer/",
    ] {
        assert!(script.contains(pin), "signing tools must pin {pin}");
    }

    // SHA-256 file digest and an RFC 3161 SHA-256 timestamp, so signatures
    // outlive Artifact Signing's short-lived certificates.
    for flag in [
        "'/fd', 'SHA256'",
        "'/tr', 'http://timestamp.acs.microsoft.com'",
        "'/td', 'SHA256'",
        "'/dlib'",
        "'/dmdf'",
    ] {
        assert!(script.contains(flag), "signtool must pass {flag}");
    }

    // Only the Azure CLI credential left by azure/login may authenticate.
    for excluded in [
        "EnvironmentCredential",
        "WorkloadIdentityCredential",
        "ManagedIdentityCredential",
        "SharedTokenCacheCredential",
        "VisualStudioCredential",
        "VisualStudioCodeCredential",
        "AzurePowerShellCredential",
        "AzureDeveloperCliCredential",
        "InteractiveBrowserCredential",
    ] {
        assert!(script.contains(&format!("'{excluded}'")), "must exclude {excluded}");
    }
    assert!(!script.contains("'AzureCliCredential'"));

    // Every signed file is verified against the one reviewed publisher.
    assert!(script.contains(
        "$ExpectedSubject = 'CN=Dain Im, O=Dain Im, L=Fort Lee, S=nj, C=US'"
    ));
    assert!(script.contains("Get-AuthenticodeSignature"));
    assert!(script.contains("-ne 'Valid'"));
    assert!(script.contains("-cne $ExpectedSubject"));
    assert!(script.contains("TimeStamperCertificate"));
    assert!(script.contains("'verify', '/pa'"));
    assert!(script.contains("[switch]$VerifyOnly"));

    // The Windows CI job exercises the verifier without Azure access.
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    assert!(ci.contains(r".\scripts\tests\test-authenticode-verify.ps1"));
    assert!(!ci.contains("environment: release-signing") && !ci.contains("id-token"));
}

#[test]
fn ffmpeg_upstream_record_pins_the_unmodified_btbn_build() {
    let root = workspace_root();
    let read_json = |name: &str| -> serde_json::Value {
        serde_json::from_str(
            &fs::read_to_string(root.join("apps/clipline-app").join(name))
                .unwrap_or_else(|e| panic!("read {name}: {e}")),
        )
        .unwrap_or_else(|e| panic!("parse {name}: {e}"))
    };
    let upstream = read_json("ffmpeg-upstream.json");
    let manifest = read_json("ffmpeg-runtime.json");

    assert_eq!(upstream["schema_version"].as_u64(), Some(1));
    assert_eq!(upstream["provider"], "BtbN/FFmpeg-Builds");
    let tag = upstream["release_tag"].as_str().expect("upstream release tag");
    let url = upstream["archive_url"].as_str().expect("upstream archive URL");
    assert!(url.starts_with(&format!(
        "https://github.com/BtbN/FFmpeg-Builds/releases/download/{tag}/"
    )));
    assert!(upstream["archive_name"]
        .as_str()
        .is_some_and(|name| name.ends_with("win64-lgpl-shared-8.1.zip") && url.ends_with(name)));
    assert_eq!(upstream["builds_repository"], "https://github.com/BtbN/FFmpeg-Builds");
    assert_eq!(upstream["ffmpeg_repository"], "https://github.com/FFmpeg/FFmpeg");
    let is_full_sha = |value: &serde_json::Value| {
        value.as_str().is_some_and(|sha| {
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
    };
    assert!(is_full_sha(&upstream["builds_commit"]), "pin the FFmpeg-Builds revision");
    assert!(is_full_sha(&upstream["ffmpeg_commit"]), "pin the FFmpeg source revision");
    let ffmpeg_commit = upstream["ffmpeg_commit"].as_str().unwrap();
    assert_eq!(
        manifest["ffmpeg_source_url"],
        format!("https://github.com/FFmpeg/FFmpeg/commit/{ffmpeg_commit}")
    );
    let files = upstream["files"].as_array().expect("upstream files");
    assert_eq!(files.len(), 9);
    for name in ["LICENSE.txt", "ffmpeg.exe"] {
        assert!(files.iter().any(|file| file["staged_name"] == name));
    }

    for field in ["archive_root", "version_line", "required_configuration", "forbidden_configuration"] {
        assert_eq!(upstream[field], manifest[field], "upstream {field}");
    }
    let signed = manifest["allowed_files"].as_array().unwrap();
    assert_eq!(signed.len(), files.len());
    for (original, staged) in files.iter().zip(signed) {
        assert_eq!(original["archive_path"], staged["archive_path"]);
        assert_eq!(original["staged_name"], staged["staged_name"]);
        if original["staged_name"] == "LICENSE.txt" {
            assert_eq!(original, staged);
        } else {
            assert_ne!(original["sha256"], staged["sha256"]);
        }
    }
}

#[test]
fn ffmpeg_runtime_releases_are_signed_in_isolation_and_published_immutably() {
    let root = workspace_root();
    let workflow = fs::read_to_string(root.join(".github/workflows/ffmpeg-runtime.yml"))
        .expect("FFmpeg runtime release workflow");
    let (head, jobs) = workflow.split_once("\njobs:").expect("jobs");
    let (sign, publish) = jobs.split_once("\n  publish:").expect("separate publish job");

    // Only reviewed ffmpeg-runtime tags on develop reach the signing identity.
    assert!(head.contains("tags:\n      - \"ffmpeg-runtime-*\""));
    assert!(!head.contains("workflow_dispatch") && !head.contains("pull_request"));
    assert!(head.contains("permissions:\n  contents: read"));
    assert!(sign.contains("environment: release-signing"));
    assert!(sign.contains("id-token: write"));
    assert!(sign.contains("git merge-base --is-ancestor $env:GITHUB_SHA origin/develop"));
    assert!(sign.contains("'^ffmpeg-runtime-[1-9][0-9]*$'"));

    // Azure is held only around signing, through the one pinned entry point.
    let login = sign.find("uses: azure/login@a641126d1b8aa4d1fa005f4f92df94a3a4c4c906 # v3.1.0");
    let prepare = sign.find("-Phase Prepare");
    let signing = sign.find(r".\scripts\sign-authenticode.ps1 @files");
    let logout = sign.find("az logout");
    let package = sign.find("-Phase Package");
    assert!(
        prepare < login && login < signing && signing < logout && logout < package,
        "prepare, login, sign, logout, package must run in that order"
    );
    assert!(prepare.is_some() && package.is_some());
    assert!(!sign.contains("contents: write") && !sign.contains("secrets."));

    // Publishing has repository write access but never the signing identity.
    assert!(publish.contains("contents: write"));
    for forbidden in ["environment:", "id-token", "azure/", "secrets."] {
        assert!(!publish.contains(forbidden), "publish must not use {forbidden}");
    }
    for flag in ["--verify-tag", "--prerelease", "--latest=false"] {
        assert!(publish.contains(flag), "runtime releases need {flag}");
    }
    assert!(publish.contains("sha256sum --check --strict SHA256SUMS"));
    assert!(publish.contains("releases/download/$GITHUB_REF_NAME/$name"));
    assert!(!workflow.contains("release delete") && !workflow.contains("--clobber"));

    // Packaging verifies signatures and upstream bytes and ships the LGPL source.
    let package_script = fs::read_to_string(root.join("scripts/package-ffmpeg-runtime.ps1")).unwrap();
    for required in [
        "ffmpeg-upstream.json",
        "& $signer -VerifyOnly $staged",
        "Assert-PinnedFile $staged",
        "codeload.github.com/FFmpeg/FFmpeg/tar.gz/",
        "codeload.github.com/BtbN/FFmpeg-Builds/tar.gz/",
        "SOURCES.md",
        "NOTICE.md",
        "CLIPLINE_FFMPEG",
        "SHA256SUMS",
    ] {
        assert!(package_script.contains(required), "packaging must include {required}");
    }

    // Linux `sha256sum --check` in the publish job reads CRLF as part of each
    // filename, so the Windows sign job must write LF checksum lines.
    assert!(package_script.contains(r#"(($sums -join "`n") + "`n")"#));
    assert!(!package_script.contains("Set-Content -LiteralPath (Join-Path $release 'SHA256SUMS')"));

    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    assert!(ci.contains(r".\scripts\tests\test-ffmpeg-runtime-package.ps1"));
}
