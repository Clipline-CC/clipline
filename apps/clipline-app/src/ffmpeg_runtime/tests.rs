use super::*;

fn mft_h264() -> EncoderCapability {
    EncoderCapability {
        api: EncoderApi::Mft,
        backend: EncoderBackend::Amf,
        codecs: vec![Codec::H264],
    }
}

fn ffmpeg_nvenc() -> EncoderCapability {
    EncoderCapability {
        api: EncoderApi::Ffmpeg,
        backend: EncoderBackend::Nvenc,
        codecs: vec![Codec::H264],
    }
}

fn svt_av1() -> EncoderCapability {
    EncoderCapability {
        api: EncoderApi::Ffmpeg,
        backend: EncoderBackend::SvtAv1,
        codecs: vec![Codec::Av1],
    }
}

#[test]
fn mft_capability_allows_recording_without_ffmpeg() {
    assert!(recording_without_ffmpeg_possible(&[mft_h264()]));
    assert!(!recording_without_ffmpeg_possible(&[
        ffmpeg_nvenc(),
        svt_av1()
    ]));
    assert!(!recording_without_ffmpeg_possible(&[]));
    assert!(!recording_without_ffmpeg_possible(&[EncoderCapability {
        api: EncoderApi::Mft,
        backend: EncoderBackend::Amf,
        codecs: vec![],
    }]));
}

#[test]
fn required_reasons_always_include_poster_sidecar_and_share_export() {
    let reasons = ffmpeg_required_for(&[mft_h264()]);
    assert!(reasons.contains(&FfmpegRequirementReason::Poster));
    assert!(reasons.contains(&FfmpegRequirementReason::AudioSidecarExtract));
    assert!(reasons.contains(&FfmpegRequirementReason::ShareableClipboardExport));
    assert!(!reasons.contains(&FfmpegRequirementReason::SvtAv1));
    assert!(!reasons.contains(&FfmpegRequirementReason::FfmpegBackendEncoder));
}

#[test]
fn ffmpeg_capabilities_add_backend_and_svt_reasons() {
    let reasons = ffmpeg_required_for(&[mft_h264(), ffmpeg_nvenc(), svt_av1()]);
    assert!(reasons.contains(&FfmpegRequirementReason::FfmpegBackendEncoder));
    assert!(reasons.contains(&FfmpegRequirementReason::SvtAv1));
    assert!(reasons.contains(&FfmpegRequirementReason::ShareableClipboardExport));
}

#[test]
fn ensure_noop_only_for_managed_verified() {
    assert!(ensure_ffmpeg_runtime_is_noop(
        FfmpegDiscoveryKind::ManagedVerified
    ));
    assert!(!ensure_ffmpeg_runtime_is_noop(
        FfmpegDiscoveryKind::ExternalUnmanaged
    ));
    assert!(!ensure_ffmpeg_runtime_is_noop(FfmpegDiscoveryKind::Missing));
}

#[test]
fn only_a_blocked_current_managed_runtime_refuses_download() {
    assert_eq!(
        ensure_action(FfmpegDiscoveryKind::ManagedVerified, true),
        EnsureAction::RefuseBlocked
    );
    for kind in [
        FfmpegDiscoveryKind::SupersededManaged,
        FfmpegDiscoveryKind::ExternalUnmanaged,
        FfmpegDiscoveryKind::Missing,
    ] {
        assert_eq!(ensure_action(kind, true), EnsureAction::Install);
    }
    assert_eq!(
        ensure_action(FfmpegDiscoveryKind::ManagedVerified, false),
        EnsureAction::AlreadyReady
    );
    assert_eq!(
        ensure_action(FfmpegDiscoveryKind::ExternalUnmanaged, false),
        EnsureAction::Install
    );
    assert_eq!(
        ensure_action(FfmpegDiscoveryKind::Missing, false),
        EnsureAction::Install
    );
}

#[test]
fn blocked_dto_carries_symbol_code_and_message() {
    let block =
        clipline_capture::app_control::block_from_exit_code(Some(0xC0E9_0002_u32 as i32)).unwrap();
    let dto = FfmpegBlockedDto::from(&block);
    assert_eq!(dto.symbol, "STATUS_SYSTEM_INTEGRITY_POLICY_VIOLATION");
    assert_eq!(dto.code, "0xC0E90002");
    assert!(dto.message.starts_with("Windows blocked FFmpeg"));
    let json = serde_json::to_value(&dto).unwrap();
    assert_eq!(json["code"], "0xC0E90002");
}

#[test]
fn classify_discovery_prefers_managed_over_locate() {
    assert_eq!(
        classify_ffmpeg_discovery(true, true),
        FfmpegDiscoveryKind::ManagedVerified
    );
    assert_eq!(
        classify_ffmpeg_discovery(false, true),
        FfmpegDiscoveryKind::ExternalUnmanaged
    );
    assert_eq!(
        classify_ffmpeg_discovery(false, false),
        FfmpegDiscoveryKind::Missing
    );
}

#[test]
fn shareable_clipboard_affordance_mentions_install() {
    let copy = install_affordance_copy(FfmpegRequirementReason::ShareableClipboardExport);
    assert!(copy.to_ascii_lowercase().contains("install"));
    assert!(copy.to_ascii_lowercase().contains("ffmpeg"));
    assert!(copy.to_ascii_lowercase().contains("shareable"));
}

#[test]
fn signed_manifest_remembers_the_original_managed_install() {
    let manifest =
        parse_ffmpeg_runtime_manifest(include_str!("../../ffmpeg-runtime.json")).unwrap();
    let original = manifest
        .supersedes
        .iter()
        .find(|entry| entry.release_tag == "autobuild-2026-06-30-13-34")
        .expect("previously shipped managed FFmpeg");
    assert_eq!(
        original.manifest_sha256,
        "b01a3e59cda09a871240a99080435865fc78fef5abeef914844d6cb57a9e51ca"
    );
    let upstream: serde_json::Value =
        serde_json::from_str(include_str!("../../ffmpeg-upstream.json")).unwrap();
    let files = upstream["files"].as_array().unwrap();
    assert_eq!(original.files.len(), files.len());
    for (prior, file) in original.files.iter().zip(files) {
        assert_eq!(prior.name, file["staged_name"]);
        assert_eq!(prior.size, file["size"]);
        assert_eq!(prior.sha256, file["sha256"]);
    }
}

#[test]
fn schema_one_accepts_unknown_fields_and_missing_supersedes() {
    let mut json: serde_json::Value =
        serde_json::from_str(include_str!("../../ffmpeg-runtime.json")).unwrap();
    json.as_object_mut().unwrap().remove("supersedes");
    json["future_field"] = true.into();
    let manifest = parse_ffmpeg_runtime_manifest(&json.to_string()).unwrap();
    assert!(manifest.supersedes.is_empty());
}

fn tiny_manifest(files: Vec<FfmpegAllowedFile>) -> FfmpegRuntimeManifest {
    FfmpegRuntimeManifest {
        schema_version: 1,
        provider: "test-provider".into(),
        release_tag: "test-tag".into(),
        published_at: "2026-01-01T00:00:00Z".into(),
        archive_name: "ffmpeg-test.zip".into(),
        archive_url: "https://example.test/ffmpeg-test.zip".into(),
        archive_sha256: "aa".repeat(32),
        archive_size: 128,
        archive_root: "ffmpeg-test-root".into(),
        version_line: "ffmpeg version test".into(),
        source_offer_url: "https://example.test/source".into(),
        ffmpeg_source_url: "https://example.test/ffmpeg".into(),
        allowed_files: files,
        supersedes: Vec::new(),
    }
}

fn write_bytes(dir: &std::path::Path, name: &str, bytes: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    hex_sha256(bytes)
}

fn write_provenance(
    dir: &std::path::Path,
    manifest: &FfmpegRuntimeManifest,
    manifest_sha256: &str,
    files: &[(String, u64, String)],
) {
    let provenance = serde_json::json!({
        "schema_version": 1,
        "provider": manifest.provider,
        "release_tag": manifest.release_tag,
        "published_at": manifest.published_at,
        "archive_name": manifest.archive_name,
        "archive_url": manifest.archive_url,
        "archive_sha256": manifest.archive_sha256,
        "manifest_sha256": manifest_sha256,
        "ffmpeg_version": manifest.version_line,
        "source_offer_url": manifest.source_offer_url,
        "ffmpeg_source_url": manifest.ffmpeg_source_url,
        "files": files.iter().map(|(name, size, sha)| serde_json::json!({
            "name": name,
            "size": size,
            "sha256": sha,
        })).collect::<Vec<_>>(),
    });
    std::fs::write(
        dir.join("PROVENANCE.json"),
        serde_json::to_string_pretty(&provenance).unwrap() + "\n",
    )
    .unwrap();
}

fn happy_tree() -> (clipline_test_utils::TestDir, FfmpegRuntimeManifest, String) {
    let dir = clipline_test_utils::TestDir::new("clipline-ffmpeg", "managed-ok");
    let exe_bytes = b"ffmpeg-bytes";
    let dll_bytes = b"avcodec-bytes";
    let exe_hash = write_bytes(dir.path(), "ffmpeg.exe", exe_bytes);
    let dll_hash = write_bytes(dir.path(), "avcodec-62.dll", dll_bytes);
    let manifest = tiny_manifest(vec![
        FfmpegAllowedFile {
            archive_path: "bin/ffmpeg.exe".into(),
            staged_name: "ffmpeg.exe".into(),
            size: exe_bytes.len() as u64,
            sha256: exe_hash.clone(),
        },
        FfmpegAllowedFile {
            archive_path: "bin/avcodec-62.dll".into(),
            staged_name: "avcodec-62.dll".into(),
            size: dll_bytes.len() as u64,
            sha256: dll_hash.clone(),
        },
    ]);
    let manifest_sha256 = hex_sha256(b"committed-manifest-bytes");
    write_provenance(
        dir.path(),
        &manifest,
        &manifest_sha256,
        &[
            ("ffmpeg.exe".into(), exe_bytes.len() as u64, exe_hash),
            ("avcodec-62.dll".into(), dll_bytes.len() as u64, dll_hash),
        ],
    );
    (dir, manifest, manifest_sha256)
}

#[test]
fn verify_accepts_happy_managed_tree() {
    let (dir, manifest, manifest_sha256) = happy_tree();
    let info = verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256)
        .expect("happy tree should verify");
    assert_eq!(info.release_tag, "test-tag");
    assert_eq!(info.ffmpeg_exe, dir.path().join("ffmpeg.exe"));
    assert!(!managed_runtime_needs_repair(&Ok(info)));
}

#[test]
#[cfg(windows)]
fn an_override_cannot_exempt_an_alias_of_the_managed_executable() {
    let (managed, _, _) = happy_tree();
    let external = clipline_test_utils::TestDir::new("clipline-ffmpeg", "external-override");
    let exe = managed.path().join("ffmpeg.exe");
    assert!(override_points_at_managed_runtime(
        &exe,
        managed.path(),
        managed.path()
    ));
    let alias = external.path().join("override.exe");
    match std::os::windows::fs::symlink_file(&exe, &alias) {
        Ok(()) => {
            assert!(override_points_at_managed_runtime(
                &alias,
                external.path(),
                managed.path()
            ));
            fs::remove_file(alias).unwrap();
        }
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_PRIVILEGE_NOT_HELD as i32) => {}
        Err(error) => panic!("create executable alias: {error}"),
    }
}

#[test]
fn discovery_observes_a_failed_managed_check_only_for_that_call() {
    let (dir, manifest, hash) = happy_tree();
    let exe = dir.path().join("ffmpeg.exe");
    fs::write(exe, b"bad").unwrap();
    let (discovery, verification) = discover_with_managed_check(Some(dir.path()), || {
        assert!(!record_candidate_verification(
            dir.path(),
            verify_managed_ffmpeg_runtime(dir.path(), &manifest, &hash)
        ));
        Discovery::Missing
    });
    assert_eq!(discovery, Discovery::Missing);
    assert!(matches!(
        verification,
        Some(Err(ManagedRuntimeVerifyError::SizeMismatch { .. }))
    ));
    let (_, verification) = discover_with_managed_check(Some(dir.path()), || Discovery::Missing);
    assert!(verification.is_none());
}

#[test]
fn verify_rejects_tampered_allowlisted_dll() {
    let (dir, manifest, manifest_sha256) = happy_tree();
    std::fs::write(dir.path().join("avcodec-62.dll"), b"tampered-dll-bytes").unwrap();
    let err = verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256)
        .expect_err("tampered DLL must fail");
    assert!(matches!(
        err,
        ManagedRuntimeVerifyError::HashMismatch { .. }
            | ManagedRuntimeVerifyError::SizeMismatch { .. }
    ));
    assert!(managed_runtime_needs_repair(&Err(err)));
}

#[test]
fn verification_detects_a_single_byte_change_with_original_size_and_mtime() {
    let (dir, manifest, hash) = happy_tree();
    let path = dir.path().join("ffmpeg.exe");
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    verify_managed_ffmpeg_runtime(dir.path(), &manifest, &hash).unwrap();

    fs::write(&path, b"Ffmpeg-bytes").unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
    assert!(matches!(
        verify_managed_ffmpeg_runtime(dir.path(), &manifest, &hash),
        Err(ManagedRuntimeVerifyError::HashMismatch { .. })
    ));
}

#[test]
fn verify_rejects_missing_or_stale_provenance() {
    let (dir, manifest, manifest_sha256) = happy_tree();
    std::fs::remove_file(dir.path().join("PROVENANCE.json")).unwrap();
    assert!(matches!(
        verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256),
        Err(ManagedRuntimeVerifyError::MissingProvenance)
    ));

    let (dir, manifest, _) = happy_tree();
    write_provenance(
        dir.path(),
        &manifest,
        "bb".repeat(32).as_str(),
        &[
            ("ffmpeg.exe".into(), 12, hex_sha256(b"ffmpeg-bytes")),
            ("avcodec-62.dll".into(), 13, hex_sha256(b"avcodec-bytes")),
        ],
    );
    let err = verify_managed_ffmpeg_runtime(dir.path(), &manifest, &"aa".repeat(32))
        .expect_err("stale provenance must fail");
    assert!(matches!(
        err,
        ManagedRuntimeVerifyError::ProvenanceMismatch { field, .. } if field == "manifest_sha256"
    ));
}

#[test]
fn runtime_status_reports_override_or_path_as_external() {
    let (dir, manifest, manifest_sha256) = happy_tree();
    let managed = ffmpeg_runtime_status(
        verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256).ok(),
        Some(Path::new("C:/tools/ffmpeg.exe")),
    );
    assert_eq!(managed.kind, FfmpegDiscoveryKind::ManagedVerified);
    assert!(ensure_ffmpeg_runtime_is_noop(managed.kind));

    // Damaged managed tree + locate hit => external, not managed.
    std::fs::write(dir.path().join("avcodec-62.dll"), b"nope").unwrap();
    let external = ffmpeg_runtime_status(
        verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256).ok(),
        Some(Path::new("C:/tools/ffmpeg.exe")),
    );
    assert_eq!(external.kind, FfmpegDiscoveryKind::ExternalUnmanaged);
    assert!(!ensure_ffmpeg_runtime_is_noop(external.kind));
    assert!(managed_runtime_needs_repair(
        &verify_managed_ffmpeg_runtime(dir.path(), &manifest, &manifest_sha256)
    ));

    let missing = ffmpeg_runtime_status(None, None);
    assert_eq!(missing.kind, FfmpegDiscoveryKind::Missing);
}

#[test]
fn managed_dir_uses_local_app_data_clipline_ffmpeg() {
    let root = Path::new("C:/Users/test/AppData/Local");
    assert_eq!(
        managed_ffmpeg_dir_from_local_app_data(Some(root)),
        Some(root.join("Clipline").join("ffmpeg"))
    );
    assert_eq!(managed_ffmpeg_dir_from_local_app_data(None), None);
}

fn replacement_for(old: &FfmpegRuntimeManifest, hash: String) -> FfmpegRuntimeManifest {
    let mut new = old.clone();
    new.supersedes.push(SupersededRuntime {
        release_tag: old.release_tag.clone(),
        manifest_sha256: hash,
        files: old
            .allowed_files
            .iter()
            .map(|file| ProvenanceFile {
                name: file.staged_name.clone(),
                size: file.size,
                sha256: file.sha256.clone(),
            })
            .collect(),
    });
    new.release_tag = "signed".into();
    new.allowed_files[0].sha256 = "ab".repeat(32);
    new
}

#[test]
fn only_the_installed_managed_tree_may_use_a_superseded_pin() {
    let (dir, old, hash) = happy_tree();
    let new = replacement_for(&old, hash);
    let info = verify_installed_runtime(dir.path(), &new, "current").unwrap();
    let status = ffmpeg_runtime_status(Some(info), None);
    assert_eq!(status.kind, FfmpegDiscoveryKind::SupersededManaged);
    assert!(verify_managed_ffmpeg_runtime(dir.path(), &new, "current").is_err());
}

#[test]
fn superseded_receipt_cannot_authorize_a_tampered_dll() {
    let (dir, old, hash) = happy_tree();
    let new = replacement_for(&old, hash);
    fs::write(dir.path().join("avcodec-62.dll"), b"avcodec-BYTES").unwrap();
    assert!(verify_installed_runtime(dir.path(), &new, "current").is_err());
}

#[test]
fn previous_file_hashes_require_the_exact_receipt() {
    let (dir, old, _) = happy_tree();
    let new = replacement_for(&old, "01".repeat(32));
    assert!(verify_installed_runtime(dir.path(), &new, "current").is_err());
}

#[test]
fn startup_replaces_only_the_selected_old_runtime_even_when_blocked() {
    let (dir, old, hash) = happy_tree();
    let new = replacement_for(&old, hash.clone());
    let info = verify_installed_runtime(dir.path(), &new, "current").unwrap();
    let path = info.ffmpeg_exe.clone();
    let block =
        clipline_capture::app_control::block_from_exit_code(Some(0xC0E9_0002_u32 as i32)).unwrap();
    assert!(startup_update_needed(
        &info,
        &Discovery::Found(path.clone())
    ));
    assert!(startup_update_needed(
        &info,
        &Discovery::Blocked {
            path: path.clone(),
            block
        }
    ));
    assert!(startup_update_needed(
        &info,
        &Discovery::Blocked {
            path: "override.exe".into(),
            block
        }
    ));
    for external in ["override.exe", "ffmpeg", "standalone/ffmpeg.exe"] {
        assert!(!startup_update_needed(
            &info,
            &Discovery::Found(external.into())
        ));
    }
    let current = verify_managed_ffmpeg_runtime(dir.path(), &old, &hash).unwrap();
    assert!(!startup_update_needed(&current, &Discovery::Found(path)));
}

#[test]
fn background_attempts_are_capped_across_restarts_per_manifest() {
    let dir = clipline_test_utils::TestDir::new("ffmpeg", "attempts");
    for _ in 0..3 {
        assert!(reserve_update_attempt(dir.path(), &"aa".repeat(32)).unwrap());
    }
    assert!(!reserve_update_attempt(dir.path(), &"aa".repeat(32)).unwrap());
    assert!(reserve_update_attempt(dir.path(), &"bb".repeat(32)).unwrap());
}

#[test]
fn simultaneous_launches_cannot_exceed_three_reservations() {
    let dir = clipline_test_utils::TestDir::new("ffmpeg", "concurrent");
    std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| reserve_update_attempt(dir.path(), &"cc".repeat(32)).unwrap()))
            .collect();
        assert_eq!(
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .filter(|ok| *ok)
                .count(),
            3
        );
    });
}
