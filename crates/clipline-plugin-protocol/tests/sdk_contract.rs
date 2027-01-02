//! Contract tests keeping `sdk/plugin-sdk/` synchronized with the real
//! `clipline-plugin-protocol` and `clipline-events` wire schemas and constants.

use std::path::{Path, PathBuf};

use clipline_events::{
    CardSummary, FieldUpdate, MarkerAllegiance, MarkerKindDef, MetadataGroup, MetadataIconItem,
    PluginStat, StoredFacet, DEFAULT_MAX_PLUGIN_IMAGES, DEFAULT_MAX_TOTAL_SIDECAR_BYTES,
    MAX_PLUGIN_DATA_BYTES, PLUGIN_DATA_SCHEMA_VERSION_V1,
};
use clipline_plugin_protocol::{
    reserved_built_in_id, HostPresentationCapabilities, PluginTrust, StepOutputOp,
    WorkerPluginManifest, CS2_ID, HOST_RESERVED_CS2_GSI_TAB_ID, MAX_BUNDLE_BYTES,
    MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES, MAX_EVENT_BYTES, MAX_INIT_FRAME_BYTES,
    MAX_OUTPUTS_PER_STEP, MAX_STATE_BYTES, MAX_STEP_FRAME_BYTES, PROTOCOL_VERSION,
};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .to_path_buf()
}

fn sdk_dir() -> PathBuf {
    repo_root().join("sdk/plugin-sdk")
}

#[test]
fn package_json_is_valid_and_dual_licensed_spdx() {
    let raw = std::fs::read_to_string(sdk_dir().join("package.json"))
        .expect("read sdk/plugin-sdk/package.json");
    let pkg: serde_json::Value = serde_json::from_str(&raw).expect("parse package.json");
    assert_eq!(pkg["name"], "@clipline/plugin-sdk");
    assert_eq!(pkg["types"], "index.d.ts");
    assert_eq!(
        pkg["license"], "(MIT OR Apache-2.0)",
        "package.json must carry the exact SPDX expression (MIT OR Apache-2.0)"
    );
}

#[test]
fn sdk_declares_and_documents_the_host_telemetry_connectors() {
    use clipline_plugin_protocol::{
        HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID, HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID,
    };
    let dts = std::fs::read_to_string(sdk_dir().join("index.d.ts")).unwrap();
    for declaration in [
        r#"type: "loopback_http_push";"#,
        r#"type: "log_file_tail";"#,
        r#"auth_mode: "body_token";"#,
        r#"auth_mode?: "bearer_header";"#,
        "body_token_pointer: string;",
        "ack_unauthorized_200?: boolean;",
        "setup_hint?: string;",
        "known_locations: KnownLogLocation[];",
        "line_prefixes: string[];",
        "backscan_bytes?: number;",
        r#"line_format?: "plain" | "unreal";"#,
        "state_prefixes?: string[];",
        "state_lines?: string[];",
        "lines: string[];",
        r#"{ telemetry_source: "cs2_gsi"; telemetry?: never }"#,
        "{ telemetry: TelemetryManifestSpec; telemetry_source?: never }",
    ] {
        assert!(dts.contains(declaration), "missing declaration {declaration}");
    }
    let readme = std::fs::read_to_string(sdk_dir().join("README.md")).unwrap();
    for text in [
        HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID,
        HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID,
        "watermark",
        "UTF-16",
        "line_prefixes",
        "state_prefixes",
        "redacts",
        "telemetry_dropped",
        "64 KiB",
        "256 lines",
        "10 Hz",
    ] {
        assert!(readme.contains(text), "missing connector documentation for {text}");
    }
}

#[test]
fn dts_matches_protocol_constants_and_wire_contracts() {
    let dts = std::fs::read_to_string(sdk_dir().join("index.d.ts"))
        .expect("read sdk/plugin-sdk/index.d.ts");

    // 1. Exact protocol and sidecar constants (1 MiB step / 2 MiB init, etc.).
    let expected_constants = [
        ("PROTOCOL_VERSION", PROTOCOL_VERSION as usize),
        ("PLUGIN_DATA_SCHEMA_VERSION_V1", PLUGIN_DATA_SCHEMA_VERSION_V1 as usize),
        ("MAX_STEP_FRAME_BYTES", MAX_STEP_FRAME_BYTES),
        ("MAX_INIT_FRAME_BYTES", MAX_INIT_FRAME_BYTES),
        ("MAX_STATE_BYTES", MAX_STATE_BYTES),
        ("MAX_EVENT_BYTES", MAX_EVENT_BYTES),
        ("MAX_BUNDLE_BYTES", MAX_BUNDLE_BYTES),
        ("MAX_OUTPUTS_PER_STEP", MAX_OUTPUTS_PER_STEP),
        ("MAX_CONSOLE_ENTRIES_PER_STEP", MAX_CONSOLE_ENTRIES_PER_STEP),
        ("MAX_CONSOLE_MESSAGE_BYTES", MAX_CONSOLE_MESSAGE_BYTES),
        ("MAX_PLUGIN_DATA_BYTES", MAX_PLUGIN_DATA_BYTES),
        ("DEFAULT_MAX_PLUGIN_IMAGES", DEFAULT_MAX_PLUGIN_IMAGES),
        ("DEFAULT_MAX_TOTAL_SIDECAR_BYTES", DEFAULT_MAX_TOTAL_SIDECAR_BYTES),
    ];
    for (name, value) in expected_constants {
        let needle = format!("export declare const {name}: {value};");
        assert!(
            dts.contains(&needle),
            "sdk/plugin-sdk/index.d.ts must declare exact constant `{needle}`"
        );
    }

    // 2. Synchronous createPlugin(ctx) -> { init?(settings), step(prevState, payload, meta) }
    //    with required `init(settings): TState` whenever `{}` is not assignable to `TState`.
    for needle in [
        "export interface PluginContext",
        "pluginId: string;",
        "pluginVersion: string;",
        "settings: Record<string, unknown>;",
        "export type PluginInstance<TState = Record<string, unknown>, TEvent = unknown>",
        "Record<string, never> extends TState",
        "init?(settings: Record<string, unknown>): TState | void;",
        "init(settings: Record<string, unknown>): TState;",
        "step(prevState: TState, payload: TEvent, meta: StepMeta): StepResult<TState>;",
        "export type CreatePluginFn<",
        "(ctx: PluginContext) => PluginInstance<TState, TEvent>",
    ] {
        assert!(
            dts.contains(needle),
            "sdk/plugin-sdk/index.d.ts missing expected entry-point contract `{needle}`"
        );
    }

    // 3. Exact 3 StepMeta fields matching PluginRuntime StepInput / __cliplineStep.
    let step_meta_start = dts
        .find("export interface StepMeta")
        .expect("StepMeta interface must exist");
    let step_meta_block = &dts[step_meta_start..];
    let step_meta_end = step_meta_block.find('}').expect("StepMeta closing brace");
    let step_meta_body = &step_meta_block[..step_meta_end];
    for field in [
        "obs_recording_s: number;",
        "now_unix_ms: number;",
        "telemetry_dropped: boolean;",
    ] {
        assert!(
            step_meta_body.contains(field),
            "StepMeta missing required field `{field}`"
        );
    }
    let field_count = step_meta_body
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.is_empty()
                && !trimmed.starts_with("//")
                && !trimmed.starts_with('*')
                && !trimmed.starts_with("/*")
                && !trimmed.starts_with("export interface")
                && trimmed.contains(':')
        })
        .count();
    assert_eq!(
        field_count, 3,
        "StepMeta must declare exactly the 3 real JS fields (obs_recording_s, now_unix_ms, telemetry_dropped), found {field_count}:\n{step_meta_body}"
    );

    // 4. Three-state FieldUpdate patch semantics (omitted = unchanged, null = clear, value = set).
    assert!(
        dts.contains("export type FieldUpdate<T> = T | null | undefined;"),
        "index.d.ts must type FieldUpdate<T> = T | null | undefined"
    );

    // 5. Verify all StepOutputOp tags and flattened define_kind fields match serde output.
    let define_kind_json = serde_json::to_value(&StepOutputOp::DefineKind {
        id: "ace".into(),
        def: MarkerKindDef {
            category: "spree".into(),
            label: "Ace".into(),
            glyph: "star".into(),
            icon_ref: Some("asset:assets/ace.png".into()),
        },
    })
    .unwrap();
    assert_eq!(define_kind_json["op"], "define_kind");
    assert_eq!(define_kind_json["id"], "ace");
    assert_eq!(define_kind_json["category"], "spree");
    assert_eq!(define_kind_json["label"], "Ace");
    assert_eq!(define_kind_json["glyph"], "star");
    assert_eq!(define_kind_json["icon_ref"], "asset:assets/ace.png");
    assert!(
        define_kind_json.get("def").is_none(),
        "define_kind must remain flattened on the wire"
    );

    let all_ops = [
        StepOutputOp::StartMatch,
        StepOutputOp::EndMatch,
        StepOutputOp::DefineKind {
            id: "k".into(),
            def: MarkerKindDef {
                category: "kill".into(),
                label: "Kill".into(),
                glyph: "crosshair".into(),
                icon_ref: None,
            },
        },
        StepOutputOp::DefineImage {
            id: "rifle".into(),
            image_ref: "asset:assets/rifle.png".into(),
        },
        StepOutputOp::UpsertMarker {
            id: "m1".into(),
            t_recording_s: Some(1.0),
            kind: "k".into(),
            label_override: FieldUpdate::Set("Headshot".into()),
            actor: FieldUpdate::Unchanged,
            target: FieldUpdate::Clear,
            image_key: FieldUpdate::Set("rifle".into()),
            target_image_key: FieldUpdate::Clear,
            allegiance: FieldUpdate::Set(MarkerAllegiance::Friendly),
            badges: FieldUpdate::Set(vec!["HS".into()]),
            importance: Some(2),
            involves_local_player: Some(true),
            estimated: Some(true),
        },
        StepOutputOp::UpsertInterval {
            id: "r1".into(),
            t_start_recording_s: Some(0.0),
            t_end_recording_s: FieldUpdate::Set(45.0),
            title: "Round 1".into(),
            subtitle: FieldUpdate::Set("CT Win".into()),
            image_ref: FieldUpdate::Clear,
            badges: FieldUpdate::Unchanged,
            stats: FieldUpdate::Set(vec![PluginStat {
                label: "Kills".into(),
                value: "2".into(),
            }]),
            url: FieldUpdate::Unchanged,
            estimated: Some(false),
            exportable: Some(true),
        },
        StepOutputOp::UpdateSnapshot {
            card: FieldUpdate::Set(CardSummary {
                title: "Mirage".into(),
                subtitle: Some("13 - 9".into()),
                icon_ref: None,
                stats: vec![],
                search_text: "mirage".into(),
            }),
            metadata_groups: FieldUpdate::Set(vec![
                MetadataGroup::Portrait {
                    title: "Player".into(),
                    subtitle: None,
                    image_ref: None,
                    stats: vec![],
                },
                MetadataGroup::IconStrip {
                    title: "Weapons".into(),
                    items: vec![MetadataIconItem {
                        label: "AK-47".into(),
                        icon_ref: None,
                        value: None,
                    }],
                },
                MetadataGroup::Stats {
                    title: "Match".into(),
                    stats: vec![],
                },
                MetadataGroup::KeyValues {
                    title: "Info".into(),
                    entries: vec![],
                },
            ]),
            facets: FieldUpdate::Set(vec![StoredFacet {
                key: "map".into(),
                label: "Map".into(),
                value: "de_mirage".into(),
                value_label: "Mirage".into(),
            }]),
            match_id: FieldUpdate::Set("de_mirage-42".into()),
        },
    ];
    for op in &all_ops {
        let val = serde_json::to_value(op).unwrap();
        let tag = val["op"].as_str().unwrap();
        let needle = format!("op: \"{tag}\";");
        assert!(
            dts.contains(&needle),
            "index.d.ts must declare StepOutputOp variant with `{needle}`"
        );
    }

    // 6. MetadataGroup discriminated by `kind` across all 4 variants.
    for kind in ["portrait", "icon_strip", "stats", "key_values"] {
        let needle = format!("kind: \"{kind}\";");
        assert!(
            dts.contains(&needle),
            "index.d.ts must declare MetadataGroup variant with `{needle}`"
        );
    }

    // 7. MarkerKindDef uses `category: string;` and non-privileged settings controls exclude `secret` / `workflow_action`.
    assert!(dts.contains("export interface MarkerKindDef"));
    assert!(dts.contains("category: string;"));
    let ctrl_start = dts
        .find("export type VolunteerSettingsControlKind")
        .expect("VolunteerSettingsControlKind must exist");
    let ctrl_end = dts[ctrl_start..].find(';').unwrap();
    let ctrl_decl = &dts[ctrl_start..ctrl_start + ctrl_end];
    for allowed in [
        "\"toggle\"",
        "\"checkbox_group\"",
        "\"select\"",
        "\"text\"",
        "\"info_list\"",
        "\"form_group\"",
        "\"help_link\"",
    ] {
        assert!(
            ctrl_decl.contains(allowed),
            "VolunteerSettingsControlKind missing {allowed}: {ctrl_decl}"
        );
    }
    for forbidden in ["\"secret\"", "\"workflow_action\""] {
        assert!(
            !ctrl_decl.contains(forbidden),
            "VolunteerSettingsControlKind must NOT advertise privileged control {forbidden}: {ctrl_decl}"
        );
    }

    // 8. Help-link controls require `href: string` via discriminated union.
    let help_start = dts
        .find("export interface HelpLinkSettingsControlDescriptor")
        .expect("HelpLinkSettingsControlDescriptor must exist");
    let help_end = dts[help_start..].find('}').unwrap();
    let help_body = &dts[help_start..help_start + help_end];
    assert!(help_body.contains("type: \"help_link\";"));
    assert!(
        help_body.contains("href: string;"),
        "HelpLinkSettingsControlDescriptor must require non-optional `href: string;`, got:\n{help_body}"
    );
    assert!(dts.contains("type: Exclude<VolunteerSettingsControlKind, \"help_link\">;"));
}

#[test]
fn p1_sdk_declares_additive_fields_on_the_correct_wire_types() {
    let dts = std::fs::read_to_string(sdk_dir().join("index.d.ts")).unwrap();
    for (name, fields) in [
        ("DefineImageOp", &["id: string;", "image_ref: string;"][..]),
        (
            "UpsertMarkerOp",
            &[
                "t_recording_s?: number | null;",
                "kind: string;",
                "image_key?: FieldUpdate<string>;",
                "target_image_key?: FieldUpdate<string>;",
                "importance?: number | null;",
                "involves_local_player?: boolean | null;",
                "estimated?: boolean | null;",
            ],
        ),
        ("UpdateSnapshotOp", &["match_id?: FieldUpdate<string>;"]),
        (
            "PluginMarker",
            &["image_key?: string;", "target_image_key?: string;", "estimated?: boolean;"],
        ),
        (
            "PluginDataV1",
            &[
                "images?: Record<string, string>;",
                "match_id?: string;",
                "recording_start_unix_ms?: number;",
            ],
        ),
        ("WorkerPluginManifest", &["min_clipline_version?: string;"]),
    ] {
        let (_, body) = dts
            .split_once(&format!("export interface {name} {{"))
            .or_else(|| dts.split_once(&format!("export type {name} = {{")))
            .unwrap_or_else(|| panic!("missing {name}"));
        let (body, _) = body.split_once("\n}").unwrap();
        for field in fields {
            assert!(body.lines().any(|line| line.trim() == *field), "{name} is missing {field}");
        }
    }
    assert!(dts.contains("| DefineImageOp"));
}

#[test]
fn parity_fixtures_validate_external_cs2_fixture_and_volunteer_quickstart_manifests() {
    // The frozen external CS2 fixture validates as an unreviewed local plugin and
    // leaves the host-owned CS2 Setup tab to the host instead of declaring it.
    let cs2_manifest_raw = std::fs::read_to_string(
        repo_root().join("crates/clipline-plugin-runtime/tests/fixtures/cs2_v1_plugin/clipline-plugin.json"),
    )
    .expect("read frozen cs2 fixture manifest");
    let cs2_manifest = WorkerPluginManifest::from_json(
        &cs2_manifest_raw,
        PluginTrust::LocalUnreviewed,
        &HostPresentationCapabilities::none_for_local(),
    )
    .expect("frozen external cs2 fixture must validate under LocalUnreviewed");
    assert_eq!(cs2_manifest.id, "clipline_cs2");
    assert_eq!(cs2_manifest.game_key, CS2_ID);
    assert!(!reserved_built_in_id(&cs2_manifest.id).is_some());
    let presentation = cs2_manifest
        .presentation
        .as_ref()
        .expect("external cs2 fixture keeps its own presentation");
    assert!(
        presentation.on_enable_workflow.is_none() && presentation.row_notice_provider.is_none(),
        "host injects the CS2 enable prompt and status provider"
    );
    assert!(
        presentation
            .settings_tabs
            .iter()
            .all(|tab| tab.id != HOST_RESERVED_CS2_GSI_TAB_ID),
        "host owns the reserved cs2_gsi Setup tab"
    );

    // Volunteer quickstart manifest documented in README.md must validate under LocalUnreviewed.
    let readme = std::fs::read_to_string(sdk_dir().join("README.md"))
        .expect("read sdk/plugin-sdk/README.md");
    assert!(
        readme.contains("clipline-plugin-test"),
        "README must document the clipline-plugin-test CLI runner"
    );
    assert!(
        readme.contains("auth"),
        "README must include an auth-stripped .jsonl capture recipe"
    );
    for stale in ["Override bundled CS2 tracker", "apps/clipline-app/plugin-seeds/cs2"] {
        assert!(!readme.contains(stale), "stale CS2 instructions: {stale}");
    }

    let marker = "```json clipline-plugin.json";
    let start = readme
        .find(marker)
        .expect("README must include a ```json clipline-plugin.json volunteer quickstart block")
        + marker.len();
    let rest = &readme[start..];
    let end = rest
        .find("```")
        .expect("closing fence for volunteer quickstart manifest");
    let quickstart_json = rest[..end].trim();
    let manifest = WorkerPluginManifest::from_json(
        quickstart_json,
        PluginTrust::LocalUnreviewed,
        &HostPresentationCapabilities::none_for_local(),
    )
    .expect("volunteer quickstart manifest in README.md must validate under LocalUnreviewed");
    assert_eq!(manifest.game_key, CS2_ID);
    assert_ne!(manifest.id, CS2_ID);
}
