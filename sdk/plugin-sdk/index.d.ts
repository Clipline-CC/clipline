/**
 * @clipline/plugin-sdk — TypeScript definitions for Clipline game-tracker plugins.
 *
 * Plugins run inside the hardened synchronous Boa ES2020 worker (`clipline-plugin-host`).
 * No module imports, network APIs, timers, or Promises are available: define a global
 * `function createPlugin(ctx)` returning `{ init?, step }`.
 *
 * SPDX-License-Identifier: (MIT OR Apache-2.0)
 */

// --- Wire protocol & sidecar budget constants -------------------------------

export declare const PROTOCOL_VERSION: 1;
export declare const PLUGIN_DATA_SCHEMA_VERSION_V1: 1;

/** Maximum JSON-encoded Init frame size (2 MiB). */
export declare const MAX_INIT_FRAME_BYTES: 2097152;
/** Maximum JSON-encoded Step / Result frame size (1 MiB). */
export declare const MAX_STEP_FRAME_BYTES: 1048576;
/** Maximum serialized plugin state size (256 KiB). */
export declare const MAX_STATE_BYTES: 262144;
/** Maximum serialized telemetry event payload size (256 KiB). */
export declare const MAX_EVENT_BYTES: 262144;
/** Maximum raw JS bundle size (1 MiB). */
export declare const MAX_BUNDLE_BYTES: 1048576;
/** Maximum `outputs` operations returned from a single `step()` call. */
export declare const MAX_OUTPUTS_PER_STEP: 128;
/** Maximum `console.{log,warn,error}` entries captured per init/step. */
export declare const MAX_CONSOLE_ENTRIES_PER_STEP: 32;
/** Maximum UTF-8 byte length per captured console message. */
export declare const MAX_CONSOLE_MESSAGE_BYTES: 512;
/** Maximum serialized `plugin_data` payload size in a clip sidecar (2 MiB). */
export declare const MAX_PLUGIN_DATA_BYTES: 2097152;
/** Default maximum total `.markers.json` sidecar file size (8 MiB). */
export declare const DEFAULT_MAX_TOTAL_SIDECAR_BYTES: 8388608;
/** Maximum number of image definitions in a recording and in a projected clip. */
export declare const DEFAULT_MAX_PLUGIN_IMAGES: 128;

// --- Synchronous plugin runtime contract ------------------------------------

/** Context object passed by the host to global `createPlugin(ctx)`. */
export interface PluginContext {
  readonly pluginId: string;
  readonly pluginVersion: string;
  readonly settings: Record<string, unknown>;
}

/**
 * Per-step host metadata passed as the 3rd argument to `step(prevState, payload, meta)`.
 *
 * Note: `Date.now()`, `new Date()`, and `Math.random()` are also deterministically
 * driven by the host for each step so worker respawns reproduce identical output.
 */
export interface StepMeta {
  /** Recording-relative timestamp in seconds for the current observation. */
  readonly obs_recording_s: number;
  /** Deterministic host wall-clock timestamp in Unix milliseconds. */
  readonly now_unix_ms: number;
  /** True if one or more observations were dropped before this step (e.g. queue/respawn). */
  readonly telemetry_dropped: boolean;
}

/** Return value of synchronous `step(prevState, payload, meta)`. */
export interface StepResult<TState = Record<string, unknown>> {
  /** Next JSON-serializable state; omit (`undefined`) to keep `prevState`. */
  state?: TState;
  /** Output operations to apply to the clip's `PluginMarkerLog`. Defaults to `[]`. */
  outputs?: StepOutputOp[];
}

/**
 * Synchronous plugin instance returned by `createPlugin(ctx)`.
 * Neither `init` nor `step` may return a `Promise` or enqueue microtasks.
 *
 * When `TState` has required fields (`{}` is not assignable to `TState`),
 * `init(settings)` is required and must return `TState` because the host
 * falls back to `{}` when `init` is omitted or returns `undefined`.
 */
export type PluginInstance<TState = Record<string, unknown>, TEvent = unknown> =
  (Record<string, never> extends TState
    ? {
        /** Optional synchronous initializer returning the initial JSON-serializable state. */
        init?(settings: Record<string, unknown>): TState | void;
      }
    : {
        /** Required synchronous initializer returning initial `TState`. */
        init(settings: Record<string, unknown>): TState;
      }) & {
    /** Synchronous state transition producing the next state and sidecar output ops. */
    step(prevState: TState, payload: TEvent, meta: StepMeta): StepResult<TState>;
  };

export type CreatePluginFn<
  TState = Record<string, unknown>,
  TEvent = unknown,
> = (ctx: PluginContext) => PluginInstance<TState, TEvent>;

// --- Sidecar data model & StepOutputOp wire schema --------------------------

/**
 * Three-state patch field on upsert/snapshot operations:
 * - omitted (`undefined`): leave existing field unchanged
 * - `null`: explicitly clear the field
 * - value `T`: set/replace the field
 */
export type FieldUpdate<T> = T | null | undefined;

export type MarkerAllegiance = "friendly" | "enemy" | "neutral";

export interface MarkerKindDef {
  /** Free-form category identifier (e.g. `"kill"`, `"death"`, `"objective"`, `"info"`). */
  category: string;
  label: string;
  /** Short fallback glyph text or host glyph identifier. */
  glyph: string;
  /** Optional `asset:assets/...` or allowed `https://...` icon reference. */
  icon_ref?: string;
}

export interface PluginStat {
  label: string;
  value: string;
}

export interface MetadataIconItem {
  label: string;
  icon_ref?: string;
  value?: string;
}

export type MetadataGroup =
  | {
      kind: "portrait";
      title: string;
      subtitle?: string;
      image_ref?: string;
      stats?: PluginStat[];
    }
  | {
      kind: "icon_strip";
      title: string;
      items: MetadataIconItem[];
    }
  | {
      kind: "stats";
      title: string;
      stats: PluginStat[];
    }
  | {
      kind: "key_values";
      title: string;
      entries: PluginStat[];
    };

export interface CardSummary {
  title: string;
  subtitle?: string;
  icon_ref?: string;
  stats?: PluginStat[];
  search_text?: string;
}

export interface StoredFacet {
  key: string;
  label: string;
  value: string;
  value_label: string;
}

/** Flattened `define_kind` output operation (`id` + `MarkerKindDef` fields). */
export interface DefineKindOp extends MarkerKindDef {
  op: "define_kind";
  id: string;
}

export interface DefineImageOp {
  op: "define_image";
  id: string;
  /** Declared `asset:assets/…` path or HTTPS URL on an approved image origin. */
  image_ref: string;
}

export interface StartMatchOp {
  op: "start_match";
}

export interface EndMatchOp {
  op: "end_match";
}

/** Update a retained marker by ID. Omitted fields preserve existing values. */
export interface UpsertMarkerOp {
  op: "upsert_marker";
  id: string;
  /** Seconds from recording start. Omitted/null preserves the retained time or uses `meta.obs_recording_s` on insert. */
  t_recording_s?: number | null;
  /** Required on inserts and updates. */
  kind: string;
  label_override?: FieldUpdate<string>;
  actor?: FieldUpdate<string>;
  target?: FieldUpdate<string>;
  /** ID from `define_image` for the actor or the event when there is no actor. */
  image_key?: FieldUpdate<string>;
  /** ID from `define_image` for the target portrait. */
  target_image_key?: FieldUpdate<string>;
  allegiance?: FieldUpdate<MarkerAllegiance>;
  badges?: FieldUpdate<string[]>;
  /** Omitted/null preserves the current value or defaults to 0 on insert. */
  importance?: number | null;
  /** Omitted/null preserves the current value or defaults to false on insert. */
  involves_local_player?: boolean | null;
  /** Whether the marker is estimated. Omitted/null preserves it or defaults to false on insert. */
  estimated?: boolean | null;
}

export interface UpsertIntervalOp {
  op: "upsert_interval";
  id: string;
  t_start_recording_s?: number;
  t_end_recording_s?: FieldUpdate<number>;
  title: string;
  subtitle?: FieldUpdate<string>;
  image_ref?: FieldUpdate<string>;
  badges?: FieldUpdate<string[]>;
  stats?: FieldUpdate<PluginStat[]>;
  url?: FieldUpdate<string>;
  estimated?: boolean;
  exportable?: boolean;
}

export interface UpdateSnapshotOp {
  op: "update_snapshot";
  card?: FieldUpdate<CardSummary>;
  metadata_groups?: FieldUpdate<MetadataGroup[]>;
  facets?: FieldUpdate<StoredFacet[]>;
  /** Producer-defined match identifier. Pass null to clear it. */
  match_id?: FieldUpdate<string>;
}

export type StepOutputOp =
  | StartMatchOp
  | EndMatchOp
  | DefineKindOp
  | DefineImageOp
  | UpsertMarkerOp
  | UpsertIntervalOp
  | UpdateSnapshotOp;

export interface PluginMarker {
  id: string;
  t_s: number;
  kind: string;
  label_override?: string;
  actor?: string;
  target?: string;
  image_key?: string;
  target_image_key?: string;
  allegiance?: MarkerAllegiance;
  badges?: string[];
  importance: number;
  involves_local_player: boolean;
  estimated?: boolean;
}

export interface PluginInterval {
  id: string;
  t_start_s: number;
  t_end_s?: number;
  title: string;
  subtitle?: string;
  image_ref?: string;
  badges?: string[];
  stats?: PluginStat[];
  url?: string;
  estimated?: boolean;
  exportable?: boolean;
}

export interface PluginDataV1 {
  schema_version: 1;
  game_key: string;
  game_name: string;
  producer_id: string;
  producer_version: string;
  partial?: boolean;
  kinds?: Record<string, MarkerKindDef>;
  images?: Record<string, string>;
  markers?: PluginMarker[];
  intervals?: PluginInterval[];
  metadata_groups?: MetadataGroup[];
  card?: CardSummary;
  facets?: StoredFacet[];
  /** Host-stamped wall-clock start of this clip, in Unix milliseconds. */
  recording_start_unix_ms?: number;
  match_id?: string;
}

// --- Plugin manifest (`clipline-plugin.json`) & PresentationManifest --------

export type ManifestRecordingMode = "replays_only" | "full_session";

/** Non-privileged settings control kinds available to local / volunteer plugins. */
export type VolunteerSettingsControlKind =
  | "toggle"
  | "checkbox_group"
  | "select"
  | "text"
  | "info_list"
  | "form_group"
  | "help_link";

export interface SettingsSelectOption {
  value: string;
  label: string;
}

export interface SettingsCheckboxItem {
  /** Must use a `config.<key>` binding for volunteer plugins. */
  binding: string;
  label: string;
}

export interface SettingsCheckboxSection {
  label: string;
  items?: SettingsCheckboxItem[];
}

export interface HelpLinkSettingsControlDescriptor {
  type: "help_link";
  id?: string;
  label?: string;
  description?: string;
  /** Required public `https://` destination URL (validated by the host). */
  href: string;
  aria_label?: string;
}

export interface ConfigSettingsControlDescriptor {
  type: Exclude<VolunteerSettingsControlKind, "help_link">;
  id?: string;
  label?: string;
  description?: string;
  /** Volunteer plugins may bind only to `config.<key>` (plaintext JSON config). */
  binding?: string;
  placeholder?: string;
  input_mode?: string;
  autocomplete?: string;
  aria_label?: string;
  variant?: string;
  default_value?: unknown;
  options?: SettingsSelectOption[];
  sections?: SettingsCheckboxSection[];
  items?: unknown[];
  controls?: SettingsControlDescriptor[];
}

export type SettingsControlDescriptor =
  | HelpLinkSettingsControlDescriptor
  | ConfigSettingsControlDescriptor;

export interface SettingsTabDescriptor {
  /** Tab ID. The host owns `"cs2_gsi"`, `"plugin_connection"`, and `"plugin_log_source"`. */
  id: string;
  label: string;
  controls?: SettingsControlDescriptor[];
}

export interface SearchFacetValueDescriptor {
  value: string;
  label: string;
}

export interface SearchFacetDescriptor {
  key: string;
  prefixes: string[];
  chip_label: string;
  hint?: string;
  values?: SearchFacetValueDescriptor[];
}

export interface EventRailPresentation {
  enabled: boolean;
  title: string;
  layout?: string;
  icons?: Record<string, string>;
}

export interface PlayBlocksPresentation {
  enabled: boolean;
  source: string;
  estimated_label?: string;
}

export interface PlayRailPresentation {
  enabled: boolean;
  title: string;
}

export interface MetadataPanelPresentation {
  enabled: boolean;
  fields?: unknown[];
}

export interface MarkerCategoryPresentation {
  singular: string;
  plural: string;
  glyph: string;
}

export interface MarkerKindPresentation {
  category: string;
  icon?: string;
  glyph?: string;
  glyph_icon?: string;
}

export interface PresentationManifest {
  marker_kinds?: Record<string, MarkerKindPresentation>;
  marker_categories?: Record<string, MarkerCategoryPresentation>;
  event_rail?: EventRailPresentation;
  play_blocks?: PlayBlocksPresentation;
  play_rail?: PlayRailPresentation;
  metadata_panel?: MetadataPanelPresentation;
  search_facets?: SearchFacetDescriptor[];
  settings_tabs?: SettingsTabDescriptor[];
}

export type LogLocationRoot = "local_appdata" | "appdata" | "documents" | "steam_library";

export interface KnownLogLocation {
  root: LogLocationRoot;
  /** Relative directory under the selected host root. */
  rel: string;
  /** Filename pattern with optional `*` and `?` wildcards. */
  filename_glob: string;
}

export type LoopbackHttpPushTelemetry = {
  type: "loopback_http_push";
  /** Acknowledge auth failures with HTTP 200 for clients that retry on 401. Defaults to false. */
  ack_unauthorized_200?: boolean;
  /** Plain text shown in the host-owned Connection tab. */
  setup_hint?: string;
} & (
  | { auth_mode?: "bearer_header"; body_token_pointer?: never }
  | {
      auth_mode: "body_token";
      /** RFC 6901 pointer to the credential string the host strips before the step. */
      body_token_pointer: string;
    }
);

export interface LogFileTailTelemetry {
  type: "log_file_tail";
  /** Candidate discovery locations. The user must confirm a source in Settings. */
  known_locations: KnownLogLocation[];
  /** One to sixteen literal, case-sensitive prefixes. The host drops other lines. */
  line_prefixes: string[];
  /**
   * `unreal`: compare prefixes with what follows Unreal Engine's UTC time and
   * frame, such as `[2027.01.02-09.35.03:503][ 83]`. Lines keep that part.
   */
  line_format?: "plain" | "unreal";
  /**
   * Up to eight prefixes for the game's current state. Each has to start with
   * one of the `line_prefixes`. One `*` stands for any text, such as in
   * `LogFlow: [*] changed to InGame`. See `LogFileTailEvent.state_lines`.
   */
  state_prefixes?: string[];
  /** UTF-8 lookback from EOF on session start, up to 65536 bytes. Defaults to zero. */
  backscan_bytes?: number;
  /** Plain text shown in the host-owned Log Source tab. */
  setup_hint?: string;
}

export type TelemetryManifestSpec = LoopbackHttpPushTelemetry | LogFileTailTelemetry;

/** Log tail step payload. The host redacts these complete, prefix-matched UTF-8 lines. */
export interface LogFileTailEvent {
  lines: string[];
  /**
   * Only in the first event from a log source: the newest earlier line for each of the
   * `state_prefixes`, in file order. Use them to find out whether a match is
   * running, not to add markers.
   */
  state_lines?: string[];
}

export type WorkerPluginManifest = {
  schema_version: 1;
  /** Distinct lowercase plugin ID (cannot reuse reserved built-ins: `league_of_legends`, `valorant`, `osu`, `cs2`). */
  id: string;
  version: string;
  /** Minimum host version as MAJOR.MINOR.PATCH. */
  min_clipline_version?: string;
  /** Game key for clip attribution. CS2 GSI requires `"cs2"` and `"cs2.exe"` in executable_names. */
  game_key: string;
  game_name: string;
  summary: string;
  default_enabled?: boolean;
  recording_mode: ManifestRecordingMode;
  /**
   * Lets `start_match` and `end_match` start and stop full recordings when the
   * user picks Full matches for the game. Needs the user's approval.
   */
  match_recording?: boolean;
  executable_names: string[];
  /** Relative path to the synchronous JS bundle (e.g. `"transform.js"`). */
  entry: string;
  /** Allowed public `https://` image origins (e.g. `["https://cdn.example.com"]`). */
  remote_image_origins?: string[];
  /** Declared local PNG/WebP assets strictly under `assets/` (e.g. `{ "icon": "assets/icon.png" }`). */
  assets?: Record<string, string>;
  presentation?: PresentationManifest;
} & (
  | { telemetry_source: "cs2_gsi"; telemetry?: never }
  | { telemetry: TelemetryManifestSpec; telemetry_source?: never }
);
