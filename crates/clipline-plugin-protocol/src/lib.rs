//! Neutral protocol definitions, plugin ID/URL/manifest validation, and bounded
//! pre-newline JSONL framing shared between the Clipline host,
//! `clipline-plugin-host`, and `clipline-plugin-test`.

pub mod framing;
pub mod ids;
pub mod manifest;
pub mod messages;
pub mod presentation;
pub mod urls;

pub use framing::{
    read_bounded_line, write_bounded_line, FrameError, MAX_INIT_FRAME_BYTES, MAX_STEP_FRAME_BYTES,
};
pub use ids::{
    reserved_built_in_id, validate_plugin_id, CS2_ID, LEAGUE_OF_LEGENDS_ID, MAX_PLUGIN_ID_LEN,
    OSU_ID, RESERVED_BUILT_IN_IDS, VALORANT_ID,
};
pub use manifest::{
    is_plugin_hosted_event_source, CanonicalLogFileTail, CanonicalLoopbackHttpPush, LogLineFormat,
    CanonicalTelemetry, HttpPushAuthMode, KnownLogLocation, LogLocationRoot, ManifestRecordingMode,
    TelemetryManifestSpec, WorkerPluginManifest, CS2_GSI_EVENT_SOURCE, GAME_PROFILE_SCHEMA_VERSION,
};
pub use messages::{
    encode_init_frame, encode_step_frame, encode_worker_frame, validate_hello, validate_ready,
    validate_step_result, ConsoleEntry, ConsoleLevel, HostMessage, StepOutputOp, WorkerMessage,
    MAX_BUNDLE_BYTES, MAX_CONSOLE_ENTRIES_PER_STEP, MAX_CONSOLE_MESSAGE_BYTES, MAX_EVENT_BYTES,
    MAX_OUTPUTS_PER_STEP, MAX_STATE_BYTES, PROTOCOL_VERSION,
};
pub use presentation::{
    ActorIconPresentation, DataDragonPresentation, EventRailPresentation, GalleryCardPresentation,
    GalleryPresentation, HostPresentationCapabilities, MarkerCategoryPresentation,
    MarkerKindPresentation, MarkerKindRailPresentation, MetadataPanelPresentation,
    PlayBlocksPresentation, PlayRailPresentation, PluginTrust, PresentationManifest,
    SearchFacetDescriptor, SearchFacetValueDescriptor, SettingsCheckboxItem,
    SettingsCheckboxSection, SettingsControlDescriptor, SettingsControlKind, SettingsSelectOption,
    SettingsTabDescriptor, HOST_RESERVED_CS2_GSI_TAB_ID, HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID,
    HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID,
};
pub use urls::{
    is_valid_host, normalize_assets_subtree_path, normalize_https_origin,
    normalize_relative_asset_path, parse_https_url_and_origin, validate_external_https_url,
    MAX_EXTERNAL_URL_LEN,
};
