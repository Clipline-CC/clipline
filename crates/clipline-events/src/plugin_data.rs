//! Typed `plugin_data` v1 sidecar schema, live recording-timeline
//! [`PluginMarkerLog`], trim rebasing, and sidecar budget enforcement.
//!
//! `ClipMarkers.plugin_data` stays `Option<Box<serde_json::value::RawValue>>`
//! on the general reader so unsupported future `schema_version`s or malformed
//! payloads never fail sidecar reads. Callers interpret `plugin_data` strictly
//! through [`parse_plugin_data`].

use std::collections::{BTreeMap, BTreeSet};

use serde::de::{DeserializeOwned, Deserializer};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::markers::ClipMarkers;

pub const PLUGIN_DATA_SCHEMA_VERSION_V1: u32 = 1;
pub const MAX_PLUGIN_DATA_BYTES: usize = 2 * 1024 * 1024;
pub const DEFAULT_MAX_TOTAL_SIDECAR_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_MAX_PLUGIN_MARKERS: usize = 2_000;
pub const DEFAULT_MAX_PLUGIN_INTERVALS: usize = 500;
pub const DEFAULT_MAX_PLUGIN_KINDS: usize = 100;
pub const DEFAULT_MAX_PLUGIN_IMAGES: usize = 128;
pub const DEFAULT_MAX_PLUGIN_FACETS: usize = 32;
pub const DEFAULT_MAX_PLUGIN_METADATA_GROUPS: usize = 32;
pub const DEFAULT_CLOCK_SKEW_TOLERANCE_S: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginDataBudget {
    pub max_total_sidecar_bytes: usize,
    pub max_plugin_bytes: usize,
    pub max_markers: usize,
    pub max_intervals: usize,
    pub max_kinds: usize,
    pub max_images: usize,
    pub max_facets: usize,
    pub max_metadata_groups: usize,
}

impl Default for PluginDataBudget {
    fn default() -> Self {
        Self {
            max_total_sidecar_bytes: DEFAULT_MAX_TOTAL_SIDECAR_BYTES,
            max_plugin_bytes: MAX_PLUGIN_DATA_BYTES,
            max_markers: DEFAULT_MAX_PLUGIN_MARKERS,
            max_intervals: DEFAULT_MAX_PLUGIN_INTERVALS,
            max_kinds: DEFAULT_MAX_PLUGIN_KINDS,
            max_images: DEFAULT_MAX_PLUGIN_IMAGES,
            max_facets: DEFAULT_MAX_PLUGIN_FACETS,
            max_metadata_groups: DEFAULT_MAX_PLUGIN_METADATA_GROUPS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkerAllegiance {
    Friendly,
    Enemy,
    Neutral,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkerKindDef {
    pub category: String,
    pub label: String,
    pub glyph: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginStat {
    pub label: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataIconItem {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MetadataGroup {
    Portrait {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        stats: Vec<PluginStat>,
    },
    IconStrip {
        title: String,
        items: Vec<MetadataIconItem>,
    },
    Stats {
        title: String,
        stats: Vec<PluginStat>,
    },
    KeyValues {
        title: String,
        entries: Vec<PluginStat>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardSummary {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stats: Vec<PluginStat>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub search_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFacet {
    pub key: String,
    pub label: String,
    pub value: String,
    pub value_label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginMarker {
    pub id: String,
    pub t_s: f64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_image_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allegiance: Option<MarkerAllegiance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
    pub importance: u8,
    pub involves_local_player: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub estimated: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginInterval {
    pub id: String,
    pub t_start_s: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_end_s: Option<f64>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stats: Vec<PluginStat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub estimated: bool,
    #[serde(default)]
    pub exportable: bool,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginDataV1 {
    pub schema_version: u32,
    pub game_key: String,
    pub game_name: String,
    pub producer_id: String,
    pub producer_version: String,
    #[serde(default)]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kinds: BTreeMap<String, MarkerKindDef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<PluginMarker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub intervals: Vec<PluginInterval>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metadata_groups: Vec<MetadataGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<CardSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<StoredFacet>,
    /// Host wall-clock timestamp for the start of the saved clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording_start_unix_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_id: Option<String>,
    #[serde(flatten, default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedPluginData {
    Absent,
    V1(Box<PluginDataV1>),
    Unsupported,
}

/// Three-state update field distinguishing omitted (`Unchanged`) from
/// explicitly cleared (`Clear`, e.g. JSON `null`) and updated (`Set(T)`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum FieldUpdate<T> {
    #[default]
    Unchanged,
    Clear,
    Set(T),
}

impl<T> FieldUpdate<T> {
    pub fn is_unchanged(&self) -> bool {
        matches!(self, Self::Unchanged)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for FieldUpdate<T> {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        match Option::<T>::deserialize(deserializer)? {
            Some(value) => Ok(Self::Set(value)),
            None => Ok(Self::Clear),
        }
    }
}

impl<T: Serialize> Serialize for FieldUpdate<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unchanged | Self::Clear => serializer.serialize_none(),
            Self::Set(value) => value.serialize(serializer),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginProducerMeta {
    pub game_key: String,
    pub game_name: String,
    pub producer_id: String,
    pub producer_version: String,
}

/// A marker identified across all retained matches. JSON null and omission
/// preserve the time, importance, and flags on update. For a new or pruned id
/// they default to the observation time, 0, and false. JSON null clears fields
/// represented by `FieldUpdate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginMarkerUpsert {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub t_recording_s: Option<f64>,
    pub kind: String,
    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    pub label_override: FieldUpdate<String>,
    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    pub actor: FieldUpdate<String>,
    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    pub target: FieldUpdate<String>,
    pub image_key: FieldUpdate<String>,
    pub target_image_key: FieldUpdate<String>,
    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    pub allegiance: FieldUpdate<MarkerAllegiance>,
    #[serde(default, skip_serializing_if = "FieldUpdate::is_unchanged")]
    pub badges: FieldUpdate<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub importance: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub involves_local_player: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginIntervalUpsert {
    pub id: String,
    pub t_start_recording_s: Option<f64>,
    pub t_end_recording_s: FieldUpdate<f64>,
    pub title: String,
    pub subtitle: FieldUpdate<String>,
    pub image_ref: FieldUpdate<String>,
    pub badges: FieldUpdate<Vec<String>>,
    pub stats: FieldUpdate<Vec<PluginStat>>,
    pub url: FieldUpdate<String>,
    pub estimated: Option<bool>,
    pub exportable: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginSnapshotUpdate {
    pub card: FieldUpdate<CardSummary>,
    pub metadata_groups: FieldUpdate<Vec<MetadataGroup>>,
    pub facets: FieldUpdate<Vec<StoredFacet>>,
    pub match_id: FieldUpdate<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PluginLogOp {
    EndMatch,
    StartMatch,
    DefineKind { id: String, def: MarkerKindDef },
    DefineImage { id: String, image_ref: String },
    UpsertMarker(PluginMarkerUpsert),
    UpsertInterval(PluginIntervalUpsert),
    UpdateSnapshot(PluginSnapshotUpdate),
}

#[derive(Debug, Clone, Default, PartialEq)]
struct MatchSnapshot {
    card: Option<CardSummary>,
    metadata_groups: Vec<MetadataGroup>,
    facets: Vec<StoredFacet>,
    match_id: Option<String>,
}

#[derive(Debug, Clone)]
struct MatchRecord {
    started_at_s: f64,
    ended_at_s: Option<f64>,
    markers: Vec<PluginMarker>,
    intervals: Vec<PluginInterval>,
    snapshots: Vec<(f64, MatchSnapshot)>,
}

#[derive(Debug, Clone)]
pub struct PluginMarkerLog {
    meta: PluginProducerMeta,
    kinds: BTreeMap<String, MarkerKindDef>,
    images: BTreeMap<String, String>,
    matches: Vec<MatchRecord>,
    retained_from_s: Option<f64>,
}

pub fn parse_plugin_data(raw: Option<&RawValue>) -> ParsedPluginData {
    let Some(raw) = raw else {
        return ParsedPluginData::Absent;
    };
    #[derive(Deserialize)]
    struct VersionProbe {
        schema_version: Option<u32>,
    }
    let Ok(probe) = serde_json::from_str::<VersionProbe>(raw.get()) else {
        return ParsedPluginData::Unsupported;
    };
    if probe.schema_version != Some(PLUGIN_DATA_SCHEMA_VERSION_V1) {
        return ParsedPluginData::Unsupported;
    }
    match serde_json::from_str::<PluginDataV1>(raw.get()) {
        Ok(data) if data.schema_version == PLUGIN_DATA_SCHEMA_VERSION_V1 => {
            ParsedPluginData::V1(Box::new(data))
        }
        _ => ParsedPluginData::Unsupported,
    }
}

pub fn encode_plugin_data_v1(data: &PluginDataV1) -> Result<Box<RawValue>, String> {
    let json =
        serde_json::to_string(data).map_err(|error| format!("serialize plugin_data v1: {error}"))?;
    RawValue::from_string(json).map_err(|error| format!("encode plugin_data v1 raw json: {error}"))
}

/// Validate a worker-supplied recording-timeline offset against host bounds.
///
/// Defaults to `obs_recording_s` when `worker_t_s` is omitted. Rejects
/// non-finite, negative, or future-skewed timestamps beyond
/// `max(obs_recording_s, now_recording_s) + skew_tolerance_s`.
pub fn validate_recording_time(
    worker_t_s: Option<f64>,
    obs_recording_s: f64,
    now_recording_s: f64,
    skew_tolerance_s: f64,
) -> Result<f64, String> {
    if !obs_recording_s.is_finite() || obs_recording_s < 0.0 {
        return Err(format!("invalid observation recording time: {obs_recording_s}"));
    }
    if !now_recording_s.is_finite() || now_recording_s < 0.0 {
        return Err(format!("invalid current recording time: {now_recording_s}"));
    }
    if !skew_tolerance_s.is_finite() || skew_tolerance_s < 0.0 {
        return Err(format!("invalid skew tolerance: {skew_tolerance_s}"));
    }
    let candidate = worker_t_s.unwrap_or(obs_recording_s);
    if !candidate.is_finite() || candidate < 0.0 {
        return Err(format!("invalid worker recording time: {candidate}"));
    }
    let upper = obs_recording_s.max(now_recording_s) + skew_tolerance_s;
    if candidate > upper {
        return Err(format!(
            "worker recording time {candidate} exceeds host bound {upper}"
        ));
    }
    Ok(candidate)
}

impl PluginMarkerLog {
    pub fn new(meta: PluginProducerMeta) -> Self {
        Self {
            meta,
            kinds: BTreeMap::new(),
            images: BTreeMap::new(),
            matches: Vec::new(),
            retained_from_s: None,
        }
    }

    pub fn producer_meta(&self) -> &PluginProducerMeta {
        &self.meta
    }

    pub fn apply_ops(
        &mut self,
        ops: &[PluginLogOp],
        obs_recording_s: f64,
        now_recording_s: f64,
        skew_tolerance_s: f64,
    ) {
        if !obs_recording_s.is_finite() || obs_recording_s < 0.0 {
            return;
        }
        for op in ops {
            match op {
                PluginLogOp::EndMatch => self.end_match(obs_recording_s),
                PluginLogOp::StartMatch => self.start_match(obs_recording_s),
                PluginLogOp::DefineKind { id, def } => {
                    if !id.is_empty() {
                        self.kinds.insert(id.clone(), def.clone());
                    }
                }
                PluginLogOp::DefineImage { id, image_ref } => {
                    if !id.is_empty()
                        && !image_ref.is_empty()
                        && (self.images.len() < DEFAULT_MAX_PLUGIN_IMAGES || self.images.contains_key(id))
                    {
                        self.images.insert(id.clone(), image_ref.clone());
                    }
                }
                PluginLogOp::UpsertMarker(upsert) => {
                    let (owning_idx, existing_pos, t_s) = match upsert.t_recording_s {
                        Some(worker_t_s) => {
                            let Ok(t_s) = validate_recording_time(
                                Some(worker_t_s),
                                obs_recording_s,
                                now_recording_s,
                                skew_tolerance_s,
                            ) else {
                                continue;
                            };
                            if self.retained_from_s.is_some_and(|floor| t_s < floor) {
                                continue;
                            }
                            // Match-local IDs (e.g. CS2 `round_start-1`) repeat
                            // across matches: scope timestamped upserts (both
                            // lookup and insertion) to the match whose span owns
                            // `t_s` (or the open active match when `t_s` falls
                            // outside closed spans) so a new match never
                            // overwrites an earlier match's marker and a late
                            // backdated marker in a closed match stays deduped.
                            let owning_idx = self
                                .matches
                                .iter()
                                .rposition(|record| {
                                    t_s >= record.started_at_s
                                        && record.ended_at_s.is_none_or(|end_s| t_s <= end_s)
                                })
                                .or_else(|| {
                                    self.matches
                                        .last()
                                        .is_some_and(|record| record.ended_at_s.is_none())
                                        .then(|| self.matches.len() - 1)
                                });
                            let existing_pos = owning_idx.and_then(|idx| {
                                self.matches[idx]
                                    .markers
                                    .iter()
                                    .position(|m| m.id == upsert.id)
                                    .map(|marker_idx| (idx, marker_idx))
                            });
                            (owning_idx, existing_pos, t_s)
                        }
                        None => {
                            let existing_pos = self.matches.iter().enumerate().rev().find_map(
                                |(idx, record)| {
                                    record
                                        .markers
                                        .iter()
                                        .position(|m| m.id == upsert.id)
                                        .map(|marker_idx| (idx, marker_idx))
                                },
                            );
                            let t_s = match existing_pos {
                                Some((idx, marker_idx)) => self.matches[idx].markers[marker_idx].t_s,
                                None => {
                                    let Ok(t_s) = validate_recording_time(
                                        None,
                                        obs_recording_s,
                                        now_recording_s,
                                        skew_tolerance_s,
                                    ) else {
                                        continue;
                                    };
                                    t_s
                                }
                            };
                            if self.retained_from_s.is_some_and(|floor| t_s < floor) {
                                continue;
                            }
                            (None, existing_pos, t_s)
                        }
                    };
                    if let Some((idx, marker_idx)) = existing_pos {
                        let existing = &mut self.matches[idx].markers[marker_idx];
                        existing.t_s = t_s;
                        existing.kind = upsert.kind.clone();
                        apply_opt_update(&mut existing.label_override, &upsert.label_override);
                        apply_opt_update(&mut existing.actor, &upsert.actor);
                        apply_opt_update(&mut existing.target, &upsert.target);
                        apply_opt_update(&mut existing.image_key, &upsert.image_key);
                        apply_opt_update(&mut existing.target_image_key, &upsert.target_image_key);
                        apply_opt_update(&mut existing.allegiance, &upsert.allegiance);
                        apply_vec_update(&mut existing.badges, &upsert.badges);
                        if let Some(importance) = upsert.importance {
                            existing.importance = importance;
                        }
                        if let Some(involves_local_player) = upsert.involves_local_player {
                            existing.involves_local_player = involves_local_player;
                        }
                        if let Some(estimated) = upsert.estimated {
                            existing.estimated = estimated;
                        }
                    } else {
                        let target_match = match owning_idx {
                            Some(idx) => &mut self.matches[idx],
                            None => self.ensure_active_match(t_s),
                        };
                        target_match.markers.push(PluginMarker {
                            id: upsert.id.clone(),
                            t_s,
                            kind: upsert.kind.clone(),
                            label_override: opt_from_update(&upsert.label_override),
                            actor: opt_from_update(&upsert.actor),
                            target: opt_from_update(&upsert.target),
                            image_key: opt_from_update(&upsert.image_key),
                            target_image_key: opt_from_update(&upsert.target_image_key),
                            allegiance: opt_from_update(&upsert.allegiance),
                            badges: vec_from_update(&upsert.badges),
                            importance: upsert.importance.unwrap_or_default(),
                            involves_local_player: upsert.involves_local_player.unwrap_or_default(),
                            estimated: upsert.estimated.unwrap_or_default(),
                            extra: BTreeMap::new(),
                        });
                    }
                }
                PluginLogOp::UpsertInterval(upsert) => {
                    let t_start_s = match upsert.t_start_recording_s {
                        Some(t) => match validate_recording_time(
                            Some(t),
                            obs_recording_s,
                            now_recording_s,
                            skew_tolerance_s,
                        ) {
                            Ok(valid) => Some(valid),
                            Err(_) => continue,
                        },
                        None => None,
                    };
                    let t_end_update = match &upsert.t_end_recording_s {
                        FieldUpdate::Unchanged => FieldUpdate::Unchanged,
                        FieldUpdate::Clear => FieldUpdate::Clear,
                        FieldUpdate::Set(t) => match validate_recording_time(
                            Some(*t),
                            obs_recording_s,
                            now_recording_s,
                            skew_tolerance_s,
                        ) {
                            Ok(valid) => FieldUpdate::Set(valid),
                            Err(_) => continue,
                        },
                    };
                    let retained_from_s = self.retained_from_s;
                    let current = self.ensure_active_match(t_start_s.unwrap_or(obs_recording_s));
                    if let Some(existing) =
                        current.intervals.iter_mut().find(|i| i.id == upsert.id)
                    {
                        if let Some(start) = t_start_s {
                            existing.t_start_s = start;
                        }
                        match t_end_update {
                            FieldUpdate::Unchanged => {}
                            FieldUpdate::Clear => existing.t_end_s = None,
                            FieldUpdate::Set(end) => {
                                existing.t_end_s = Some(end.max(existing.t_start_s));
                            }
                        }
                        existing.title = upsert.title.clone();
                        apply_opt_update(&mut existing.subtitle, &upsert.subtitle);
                        apply_opt_update(&mut existing.image_ref, &upsert.image_ref);
                        apply_vec_update(&mut existing.badges, &upsert.badges);
                        apply_vec_update(&mut existing.stats, &upsert.stats);
                        apply_opt_update(&mut existing.url, &upsert.url);
                        if let Some(estimated) = upsert.estimated {
                            existing.estimated = estimated;
                        }
                        if let Some(exportable) = upsert.exportable {
                            existing.exportable = exportable;
                        }
                    } else {
                        let start = t_start_s.unwrap_or(obs_recording_s);
                        let end = match t_end_update {
                            FieldUpdate::Unchanged | FieldUpdate::Clear => None,
                            FieldUpdate::Set(end) => Some(end.max(start)),
                        };
                        if let (Some(floor), Some(closed_end)) = (retained_from_s, end) {
                            if closed_end <= floor {
                                continue;
                            }
                        }
                        current.intervals.push(PluginInterval {
                            id: upsert.id.clone(),
                            t_start_s: start,
                            t_end_s: end,
                            title: upsert.title.clone(),
                            subtitle: opt_from_update(&upsert.subtitle),
                            image_ref: opt_from_update(&upsert.image_ref),
                            badges: vec_from_update(&upsert.badges),
                            stats: vec_from_update(&upsert.stats),
                            url: opt_from_update(&upsert.url),
                            estimated: upsert.estimated.unwrap_or(false),
                            exportable: upsert.exportable.unwrap_or(false),
                            extra: BTreeMap::new(),
                        });
                    }
                }
                PluginLogOp::UpdateSnapshot(update) => {
                    let current = self.ensure_active_match(obs_recording_s);
                    let mut next = current
                        .snapshots
                        .last()
                        .map(|(_, snap)| snap.clone())
                        .unwrap_or_default();
                    apply_opt_update(&mut next.card, &update.card);
                    apply_vec_update(&mut next.metadata_groups, &update.metadata_groups);
                    apply_vec_update(&mut next.facets, &update.facets);
                    apply_opt_update(&mut next.match_id, &update.match_id);
                    if let Some((last_t, last_snap)) = current.snapshots.last_mut() {
                        if (*last_t - obs_recording_s).abs() < 1e-9 {
                            *last_snap = next;
                            continue;
                        }
                    }
                    current.snapshots.push((obs_recording_s, next));
                }
            }
        }
    }

    pub fn start_match(&mut self, start_s: f64) {
        if !start_s.is_finite() || start_s < 0.0 {
            return;
        }
        if self
            .matches
            .last()
            .is_some_and(|record| record.ended_at_s.is_none())
        {
            self.end_match(start_s);
        }
        self.matches.push(MatchRecord {
            started_at_s: start_s,
            ended_at_s: None,
            markers: Vec::new(),
            intervals: Vec::new(),
            snapshots: Vec::new(),
        });
    }

    /// Close all still-open intervals in the active match with `estimated: true`
    /// and mark the match ended at `end_s`.
    pub fn end_match(&mut self, end_s: f64) {
        if !end_s.is_finite() || end_s < 0.0 {
            return;
        }
        if let Some(current) = self.matches.last_mut() {
            close_open_intervals_in_match(current, end_s);
            if current.ended_at_s.is_none() {
                current.ended_at_s = Some(end_s.max(current.started_at_s));
            }
        }
    }

    /// Close all still-open intervals across all matches at session end with
    /// `estimated: true`.
    pub fn close_open_intervals(&mut self, end_s: f64) {
        if !end_s.is_finite() || end_s < 0.0 {
            return;
        }
        for record in &mut self.matches {
            close_open_intervals_in_match(record, end_s);
        }
    }

    /// Re-anchor all recording-timeline timestamps by `delta_s` (for example,
    /// when a recorder restarts on `StartupResize` with a new `recording_t0`).
    pub fn shift_recording_timeline(&mut self, delta_s: f64) {
        if !delta_s.is_finite() {
            return;
        }
        if let Some(floor) = self.retained_from_s.as_mut() {
            *floor = (*floor + delta_s).max(0.0);
        }
        for record in &mut self.matches {
            record.started_at_s = (record.started_at_s + delta_s).max(0.0);
            if let Some(end) = record.ended_at_s.as_mut() {
                *end = (*end + delta_s).max(record.started_at_s);
            }
            for marker in &mut record.markers {
                marker.t_s = (marker.t_s + delta_s).max(0.0);
            }
            for interval in &mut record.intervals {
                interval.t_start_s = (interval.t_start_s + delta_s).max(0.0);
                if let Some(end) = interval.t_end_s.as_mut() {
                    *end = (*end + delta_s).max(interval.t_start_s);
                }
            }
            for (t_s, _) in &mut record.snapshots {
                *t_s = (*t_s + delta_s).max(0.0);
            }
        }
    }

    /// Discard closed markers and closed intervals strictly older than
    /// `retained_from_s`, while retaining ongoing open intervals (`t_end_s: None`).
    pub fn retain_from_recording_offset(&mut self, retained_from_s: f64) {
        if !retained_from_s.is_finite() {
            return;
        }
        let floor = self
            .retained_from_s
            .map_or(retained_from_s, |current| current.max(retained_from_s));
        self.retained_from_s = Some(floor);

        for record in &mut self.matches {
            record.markers.retain(|marker| marker.t_s >= floor);
            record
                .intervals
                .retain(|interval| interval.t_end_s.is_none_or(|end_s| end_s > floor));
        }

        let last_idx = self.matches.len().saturating_sub(1);
        let mut idx = 0usize;
        self.matches.retain(|record| {
            let keep = idx == last_idx
                || record.ended_at_s.is_none_or(|end_s| end_s >= floor)
                || !record.markers.is_empty()
                || !record.intervals.is_empty();
            idx += 1;
            keep
        });
    }

    /// Project the recording-timeline log into a clip-relative [`PluginDataV1`]
    /// for `[start_s, end_s)`.
    ///
    /// Ongoing live intervals (`t_end_s: None`) are clamped to
    /// `[max(t_start_s, start_s) - start_s, end_s - start_s]` with
    /// `estimated: true` in the saved copy while staying open in `self`.
    pub fn snapshot_plugin_data(
        &self,
        start_s: f64,
        end_s: f64,
        force_partial: bool,
    ) -> Option<PluginDataV1> {
        if !start_s.is_finite() || !end_s.is_finite() || end_s <= start_s {
            return None;
        }

        let mut markers = Vec::new();
        let mut intervals = Vec::new();
        for record in &self.matches {
            for marker in &record.markers {
                if marker.t_s >= start_s && marker.t_s < end_s {
                    let mut projected = marker.clone();
                    projected.t_s -= start_s;
                    markers.push(projected);
                }
            }
            for interval in &record.intervals {
                if let Some(t_end_s) = interval.t_end_s {
                    if t_end_s > start_s && interval.t_start_s < end_s {
                        let mut projected = interval.clone();
                        projected.t_start_s = interval.t_start_s.max(start_s) - start_s;
                        projected.t_end_s = Some(t_end_s.min(end_s) - start_s);
                        intervals.push(projected);
                    }
                } else if interval.t_start_s < end_s {
                    let mut projected = interval.clone();
                    projected.t_start_s = interval.t_start_s.max(start_s) - start_s;
                    projected.t_end_s = Some(end_s - start_s);
                    projected.estimated = true;
                    intervals.push(projected);
                }
            }
        }
        markers.sort_by(|a, b| a.t_s.total_cmp(&b.t_s));
        intervals.sort_by(|a, b| a.t_start_s.total_cmp(&b.t_start_s));

        let active_snapshot = self.snapshot_active_at(start_s, end_s);
        let match_id = active_snapshot.and_then(|snap| snap.match_id.clone());
        let (card, metadata_groups, facets) = match active_snapshot {
            Some(snap) => (
                snap.card.clone(),
                snap.metadata_groups.clone(),
                snap.facets.clone(),
            ),
            None => (None, Vec::new(), Vec::new()),
        };

        let has_content = force_partial
            || !markers.is_empty()
            || !intervals.is_empty()
            || !metadata_groups.is_empty()
            || card.is_some()
            || !facets.is_empty()
            || match_id.is_some();
        if !has_content {
            return None;
        }

        let referenced_kinds: BTreeSet<&str> =
            markers.iter().map(|m| m.kind.as_str()).collect();
        let kinds = self
            .kinds
            .iter()
            .filter(|(k, _)| referenced_kinds.contains(k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        Some(PluginDataV1 {
            schema_version: PLUGIN_DATA_SCHEMA_VERSION_V1,
            game_key: self.meta.game_key.clone(),
            game_name: self.meta.game_name.clone(),
            producer_id: self.meta.producer_id.clone(),
            producer_version: self.meta.producer_version.clone(),
            partial: force_partial,
            kinds,
            images: project_images(&self.images, &markers),
            markers,
            intervals,
            metadata_groups,
            card,
            facets,
            recording_start_unix_ms: None,
            match_id,
            extra: BTreeMap::new(),
        })
    }

    fn ensure_active_match(&mut self, start_s: f64) -> &mut MatchRecord {
        if self
            .matches
            .last()
            .is_none_or(|record| record.ended_at_s.is_some())
        {
            self.matches.push(MatchRecord {
                started_at_s: start_s,
                ended_at_s: None,
                markers: Vec::new(),
                intervals: Vec::new(),
                snapshots: Vec::new(),
            });
        }
        self.matches.last_mut().expect("active match exists")
    }

    fn snapshot_active_at(&self, start_s: f64, end_s: f64) -> Option<&MatchSnapshot> {
        let candidate = self
            .matches
            .iter()
            .rev()
            .find(|record| {
                record.started_at_s <= end_s
                    && record.ended_at_s.is_none_or(|ended| ended > start_s)
            })
            .or_else(|| {
                self.matches
                    .iter()
                    .rev()
                    .find(|record| record.started_at_s <= end_s)
            })?;
        candidate
            .snapshots
            .iter()
            .rev()
            .find(|(t_s, _)| *t_s <= end_s)
            .map(|(_, snap)| snap)
    }
}

/// Rebase a saved [`PluginDataV1`] into a keyframe-aligned trim `[start_s, end_s)`.
///
/// Whole-match `card` and `metadata_groups` are omitted on trimmed subclips;
/// Game and producer attribution, facets, match id, and additive fields on
/// retained records are carried forward. Saved open-ended intervals (`t_end_s: None`) are
/// treated as point-anchored and kept iff `t_start_s` falls in `[start_s, end_s)`.
pub fn crop_plugin_data_v1(data: &PluginDataV1, start_s: f64, end_s: f64) -> PluginDataV1 {
    let markers: Vec<PluginMarker> = data
        .markers
        .iter()
        .filter(|m| m.t_s >= start_s && m.t_s < end_s)
        .map(|m| {
            let mut rebased = m.clone();
            rebased.t_s -= start_s;
            rebased
        })
        .collect();

    let intervals: Vec<PluginInterval> = data
        .intervals
        .iter()
        .filter_map(|interval| {
            if let Some(t_end_s) = interval.t_end_s {
                if t_end_s <= start_s || interval.t_start_s >= end_s {
                    return None;
                }
                let mut rebased = interval.clone();
                rebased.t_start_s = interval.t_start_s.max(start_s) - start_s;
                rebased.t_end_s = Some(t_end_s.min(end_s) - start_s);
                Some(rebased)
            } else if interval.t_start_s >= start_s && interval.t_start_s < end_s {
                let mut rebased = interval.clone();
                rebased.t_start_s -= start_s;
                Some(rebased)
            } else {
                None
            }
        })
        .collect();

    let referenced_kinds: BTreeSet<&str> = markers.iter().map(|m| m.kind.as_str()).collect();
    let kinds = data
        .kinds
        .iter()
        .filter(|(k, _)| referenced_kinds.contains(k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();

    PluginDataV1 {
        schema_version: PLUGIN_DATA_SCHEMA_VERSION_V1,
        game_key: data.game_key.clone(),
        game_name: data.game_name.clone(),
        producer_id: data.producer_id.clone(),
        producer_version: data.producer_version.clone(),
        partial: data.partial,
        kinds,
        images: project_images(&data.images, &markers),
        markers,
        intervals,
        metadata_groups: Vec::new(),
        card: None,
        facets: data.facets.clone(),
        recording_start_unix_ms: data
            .recording_start_unix_ms
            .map(|ms| ms.saturating_add((start_s * 1000.0).round() as i64)),
        match_id: data.match_id.clone(),
        extra: data.extra.clone(),
    }
}

/// Fit `markers.plugin_data` strictly inside both `budget.max_plugin_bytes`
/// and the remaining serialized bytes under `budget.max_total_sidecar_bytes`,
/// enforcing per-section count caps and shedding lowest-priority plugin data
/// first while never touching core fields, bookmarks, or explicit audio mute.
///
/// Returns `Ok(true)` if any plugin record was shed or `plugin_data` was
/// dropped to protect the core sidecar.
pub fn fit_plugin_data_to_budget(
    markers: &mut ClipMarkers,
    budget: &PluginDataBudget,
) -> Result<bool, String> {
    let Some(raw) = markers.plugin_data.as_deref() else {
        return Ok(false);
    };

    let mut data = match parse_plugin_data(Some(raw)) {
        ParsedPluginData::V1(data) => *data,
        ParsedPluginData::Absent => return Ok(false),
        ParsedPluginData::Unsupported => {
            let total_len = serde_json::to_vec_pretty(markers)
                .map_err(|e| format!("measure sidecar size: {e}"))?
                .len();
            if total_len > budget.max_total_sidecar_bytes {
                markers.plugin_data = None;
                return Ok(true);
            }
            return Ok(false);
        }
    };

    let mut shed = enforce_count_caps(&mut data, budget);
    loop {
        prune_unreferenced_kinds(&mut data);
        let referenced_images = referenced_image_keys(&data.markers);
        data.images.retain(|key, _| referenced_images.contains(key.as_str()));
        while data.images.len() > budget.max_images {
            data.images.pop_last();
            shed = true;
        }
        if shed {
            data.partial = true;
        }
        let encoded = encode_plugin_data_v1(&data)?;
        let plugin_len = encoded.get().len();
        markers.plugin_data = Some(encoded);
        let total_len = serde_json::to_vec_pretty(markers)
            .map_err(|e| format!("measure sidecar size: {e}"))?
            .len();

        if plugin_len <= budget.max_plugin_bytes && total_len <= budget.max_total_sidecar_bytes {
            return Ok(shed);
        }

        if shed_next_plugin_item(&mut data) {
            shed = true;
            continue;
        }

        // Even minimal plugin metadata does not fit in the remaining sidecar
        // budget: drop plugin_data completely so core fields, bookmarks, and
        // explicit audio mute still serialize cleanly.
        markers.plugin_data = None;
        return Ok(true);
    }
}

fn enforce_count_caps(data: &mut PluginDataV1, budget: &PluginDataBudget) -> bool {
    let mut shed = false;
    if data.facets.len() > budget.max_facets {
        data.facets.truncate(budget.max_facets);
        shed = true;
    }
    if data.metadata_groups.len() > budget.max_metadata_groups {
        data.metadata_groups.truncate(budget.max_metadata_groups);
        shed = true;
    }
    if data.intervals.len() > budget.max_intervals {
        let drop_count = data.intervals.len() - budget.max_intervals;
        data.intervals.drain(0..drop_count);
        shed = true;
    }
    while data.markers.len() > budget.max_markers {
        if let Some(idx) = lowest_priority_marker_index(&data.markers) {
            data.markers.remove(idx);
            shed = true;
        } else {
            break;
        }
    }
    if data.kinds.len() > budget.max_kinds {
        let referenced: BTreeSet<String> = data.markers.iter().map(|m| m.kind.clone()).collect();
        let mut keep: Vec<String> = data
            .kinds
            .keys()
            .filter(|k| referenced.contains(*k))
            .cloned()
            .collect();
        if keep.len() < budget.max_kinds {
            for k in data.kinds.keys() {
                if !referenced.contains(k) {
                    keep.push(k.clone());
                    if keep.len() >= budget.max_kinds {
                        break;
                    }
                }
            }
        } else {
            keep.truncate(budget.max_kinds);
        }
        let keep_set: BTreeSet<String> = keep.into_iter().collect();
        let before = data.kinds.len();
        data.kinds.retain(|k, _| keep_set.contains(k));
        if data.kinds.len() < before {
            shed = true;
        }
    }
    shed
}

fn shed_next_plugin_item(data: &mut PluginDataV1) -> bool {
    if !data.images.is_empty() {
        // Optional artwork degrades cleanly to glyphs; shed images before
        // deleting gameplay markers so artwork bloat never displaces events.
        let batch = (data.images.len() / 4).max(1);
        for _ in 0..batch {
            if data.images.pop_last().is_none() {
                break;
            }
        }
        return true;
    }
    if let Some(idx) = lowest_priority_marker_index(&data.markers) {
        // Shed in batches when large so fitting converges quickly without O(n^2) serialization.
        let batch = (data.markers.len() / 8).max(1);
        for _ in 0..batch {
            if let Some(next_idx) = lowest_priority_marker_index(&data.markers) {
                data.markers.remove(next_idx);
            } else {
                break;
            }
        }
        let _ = idx;
        return true;
    }
    if !data.intervals.is_empty() {
        let batch = (data.intervals.len() / 4).max(1);
        let drop_count = batch.min(data.intervals.len());
        data.intervals.drain(0..drop_count);
        return true;
    }
    if !data.metadata_groups.is_empty() {
        data.metadata_groups.pop();
        return true;
    }
    if data.card.is_some() {
        data.card = None;
        return true;
    }
    if !data.facets.is_empty() {
        data.facets.pop();
        return true;
    }
    false
}

/// Priority key for shedding markers: non-local markers are shed before local
/// markers, and within each group lowest `importance` (then oldest `t_s`) is
/// shed first.
fn lowest_priority_marker_index(markers: &[PluginMarker]) -> Option<usize> {
    markers
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            a.involves_local_player
                .cmp(&b.involves_local_player)
                .then_with(|| a.importance.cmp(&b.importance))
                .then_with(|| a.t_s.total_cmp(&b.t_s))
        })
        .map(|(idx, _)| idx)
}

fn prune_unreferenced_kinds(data: &mut PluginDataV1) {
    let referenced: BTreeSet<&str> = data.markers.iter().map(|m| m.kind.as_str()).collect();
    data.kinds.retain(|k, _| referenced.contains(k.as_str()));
}

fn referenced_image_keys(markers: &[PluginMarker]) -> BTreeSet<&str> {
    markers
        .iter()
        .flat_map(|marker| [marker.image_key.as_deref(), marker.target_image_key.as_deref()])
        .flatten()
        .collect()
}

fn project_images(
    images: &BTreeMap<String, String>,
    markers: &[PluginMarker],
) -> BTreeMap<String, String> {
    referenced_image_keys(markers)
        .into_iter()
        .filter_map(|key| images.get(key).map(|image_ref| (key.to_owned(), image_ref.clone())))
        .take(DEFAULT_MAX_PLUGIN_IMAGES)
        .collect()
}

fn close_open_intervals_in_match(record: &mut MatchRecord, end_s: f64) {
    for interval in &mut record.intervals {
        if interval.t_end_s.is_none() {
            interval.t_end_s = Some(end_s.max(interval.t_start_s));
            interval.estimated = true;
        }
    }
}

fn apply_opt_update<T: Clone>(slot: &mut Option<T>, update: &FieldUpdate<T>) {
    match update {
        FieldUpdate::Unchanged => {}
        FieldUpdate::Clear => *slot = None,
        FieldUpdate::Set(value) => *slot = Some(value.clone()),
    }
}

fn opt_from_update<T: Clone>(update: &FieldUpdate<T>) -> Option<T> {
    match update {
        FieldUpdate::Unchanged | FieldUpdate::Clear => None,
        FieldUpdate::Set(value) => Some(value.clone()),
    }
}

fn apply_vec_update<T: Clone>(slot: &mut Vec<T>, update: &FieldUpdate<Vec<T>>) {
    match update {
        FieldUpdate::Unchanged => {}
        FieldUpdate::Clear => slot.clear(),
        FieldUpdate::Set(values) => *slot = values.clone(),
    }
}

fn vec_from_update<T: Clone>(update: &FieldUpdate<Vec<T>>) -> Vec<T> {
    match update {
        FieldUpdate::Unchanged | FieldUpdate::Clear => Vec::new(),
        FieldUpdate::Set(values) => values.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_and_crop_keep_only_referenced_images() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        let mut first = sample_marker_upsert("first", Some(1.0), 0, false);
        first.image_key = FieldUpdate::Set("actor".into());
        first.target_image_key = FieldUpdate::Set("target".into());
        let mut second = sample_marker_upsert("second", Some(2.0), 0, false);
        second.image_key = FieldUpdate::Set("later".into());
        let mut ops: Vec<_> = ["actor", "target", "later", "unused"]
            .into_iter()
            .map(|id| PluginLogOp::DefineImage {
                id: id.into(),
                image_ref: format!("asset:assets/{id}.png"),
            })
            .collect();
        ops.extend([PluginLogOp::UpsertMarker(first), PluginLogOp::UpsertMarker(second)]);
        log.apply_ops(&ops, 2.0, 2.0, 0.0);

        let projected = log.snapshot_plugin_data(0.0, 3.0, false).unwrap();
        assert_eq!(projected.images.len(), 3);
        let cropped = crop_plugin_data_v1(&projected, 0.0, 2.0);
        assert_eq!(cropped.images.keys().map(String::as_str).collect::<Vec<_>>(), ["actor", "target"]);
        assert_eq!(cropped.markers[0].target_image_key.as_deref(), Some("target"));
    }

    #[test]
    fn budget_fitting_prunes_images_after_marker_shedding_and_caps_referenced_images() {
        let mut data: PluginDataV1 = serde_json::from_value(legacy_plugin_data()).unwrap();
        data.markers[0].image_key = Some("actor".into());
        data.markers[0].target_image_key = Some("target".into());
        let mut shed_marker = data.markers[0].clone();
        shed_marker.id = "shed".into();
        shed_marker.involves_local_player = false;
        shed_marker.image_key = Some("shed".into());
        data.markers[0].involves_local_player = true;
        data.markers.push(shed_marker);
        data.images = ["actor", "target", "shed"]
            .into_iter()
            .map(|id| (id.into(), format!("asset:assets/{id}.png")))
            .collect();
        let mut sidecar = crate::MarkerLog::new().clip_markers(0.0, 4.0);
        sidecar.plugin_data = Some(encode_plugin_data_v1(&data).unwrap());
        let budget = PluginDataBudget { max_markers: 1, max_images: 1, ..Default::default() };
        assert!(fit_plugin_data_to_budget(&mut sidecar, &budget).unwrap());
        let ParsedPluginData::V1(fitted) = parse_plugin_data(sidecar.plugin_data.as_deref()) else {
            panic!("fitted plugin data");
        };
        assert_eq!(fitted.markers.len(), 1);
        assert_eq!(fitted.images, BTreeMap::from([("actor".into(), "asset:assets/actor.png".into())]));
        assert_eq!(fitted.markers[0].image_key.as_deref(), Some("actor"));
        assert!(fitted.partial);
    }
    use crate::markers::{ClipAudioTrack, ClipBookmark};

    fn cs2_meta() -> PluginProducerMeta {
        PluginProducerMeta {
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
        }
    }

    fn kill_kind() -> MarkerKindDef {
        MarkerKindDef {
            category: "combat".into(),
            label: "Kill".into(),
            glyph: "crosshair".into(),
            icon_ref: Some("asset:kill".into()),
        }
    }

    fn sample_marker_upsert(id: &str, t_s: Option<f64>, importance: u8, local: bool) -> PluginMarkerUpsert {
        PluginMarkerUpsert {
            id: id.into(),
            t_recording_s: t_s,
            kind: "kill".into(),
            label_override: FieldUpdate::Unchanged,
            actor: FieldUpdate::Set("LocalPlayer".into()),
            target: FieldUpdate::Set("Enemy".into()),
            image_key: FieldUpdate::Unchanged,
            target_image_key: FieldUpdate::Unchanged,
            allegiance: FieldUpdate::Set(MarkerAllegiance::Friendly),
            badges: FieldUpdate::Set(vec!["HS".into()]),
            importance: Some(importance),
            involves_local_player: Some(local),
            estimated: None,
        }
    }

    #[test]
    fn marker_upsert_without_a_timestamp_refines_the_previous_match() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert(
                "m", Some(2.0), 7, true,
            ))],
            2.0,
            2.0,
            0.0,
        );
        log.apply_ops(&[PluginLogOp::StartMatch], 3.0, 3.0, 0.0);
        let mut update = sample_marker_upsert("m", None, 3, false);
        update.label_override = FieldUpdate::Set("Refined".into());
        log.apply_ops(&[PluginLogOp::UpsertMarker(update)], 4.0, 4.0, 0.0);

        assert!(log.matches[1].markers.is_empty());
        let marker = &log.matches[0].markers[0];
        assert_eq!(marker.t_s, 2.0);
        assert_eq!(marker.label_override.as_deref(), Some("Refined"));
    }

    #[test]
    fn two_matches_reusing_round_marker_id_keep_both_markers_in_spanning_replay() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[
                PluginLogOp::StartMatch,
                PluginLogOp::UpsertMarker(sample_marker_upsert(
                    "round_start-1",
                    Some(15.0),
                    2,
                    false,
                )),
            ],
            15.0,
            15.0,
            0.0,
        );
        log.apply_ops(
            &[
                PluginLogOp::EndMatch,
                PluginLogOp::StartMatch,
                PluginLogOp::UpsertMarker(sample_marker_upsert(
                    "round_start-1",
                    Some(95.0),
                    2,
                    false,
                )),
            ],
            95.0,
            95.0,
            0.0,
        );

        let snapshot = log.snapshot_plugin_data(10.0, 100.0, false).unwrap();
        let times: Vec<f64> = snapshot.markers.iter().map(|m| m.t_s).collect();
        assert_eq!(times, vec![5.0, 85.0]);
    }

    #[test]
    fn repeated_backdated_upsert_for_closed_match_dedupes_in_owning_match() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(&[PluginLogOp::StartMatch], 0.0, 0.0, 0.0);
        log.apply_ops(&[PluginLogOp::EndMatch], 60.0, 60.0, 0.0);
        log.apply_ops(&[PluginLogOp::StartMatch], 70.0, 70.0, 0.0);

        let mut initial = sample_marker_upsert("kill-42", Some(59.0), 5, true);
        initial.label_override = FieldUpdate::Set("Initial".into());
        log.apply_ops(&[PluginLogOp::UpsertMarker(initial)], 71.0, 71.0, 0.0);

        let mut refined = sample_marker_upsert("kill-42", Some(59.0), 8, true);
        refined.label_override = FieldUpdate::Set("Refined".into());
        log.apply_ops(&[PluginLogOp::UpsertMarker(refined)], 72.0, 72.0, 0.0);

        let snapshot = log.snapshot_plugin_data(50.0, 75.0, false).unwrap();
        assert_eq!(snapshot.markers.len(), 1);
        assert_eq!(snapshot.markers[0].id, "kill-42");
        assert_eq!(snapshot.markers[0].t_s, 9.0);
        assert_eq!(snapshot.markers[0].label_override.as_deref(), Some("Refined"));
        assert_eq!(snapshot.markers[0].importance, 8);
    }

    #[test]
    fn marker_retention_checks_existing_time_when_observation_is_below_floor() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert(
                "m", Some(5.0), 7, true,
            ))],
            5.0,
            5.0,
            0.0,
        );
        log.retain_from_recording_offset(4.0);
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert("m", None, 3, false))],
            3.0,
            5.0,
            0.0,
        );
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert(
                "m", Some(3.0), 9, true,
            ))],
            6.0,
            6.0,
            0.0,
        );

        let data = log.snapshot_plugin_data(0.0, 10.0, false).unwrap();
        assert_eq!(data.markers.len(), 1);
        assert_eq!(data.markers[0].t_s, 5.0);
        assert_eq!(data.markers[0].importance, 3);
    }

    #[test]
    fn marker_upsert_for_a_pruned_id_uses_observation_time() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert(
                "m", Some(2.0), 7, true,
            ))],
            2.0,
            2.0,
            0.0,
        );
        log.retain_from_recording_offset(4.0);
        log.apply_ops(
            &[PluginLogOp::UpsertMarker(sample_marker_upsert("m", None, 3, false))],
            5.0,
            5.0,
            0.0,
        );

        let data = log.snapshot_plugin_data(0.0, 10.0, false).unwrap();
        assert_eq!(data.markers.len(), 1);
        assert_eq!(data.markers[0].t_s, 5.0);
    }

    #[test]
    fn legacy_v1_sidecar_omits_unset_additive_fields_when_reencoded() {
        let data: PluginDataV1 = serde_json::from_value(legacy_plugin_data()).unwrap();
        assert_eq!(data.recording_start_unix_ms, None);
        assert_eq!(data.match_id, None);
        assert!(!data.markers[0].estimated);
        let encoded = serde_json::to_value(data).unwrap();
        assert!(encoded.get("recording_start_unix_ms").is_none());
        assert!(encoded.get("match_id").is_none());
        assert!(encoded["markers"][0].get("estimated").is_none());
    }

    #[test]
    fn trim_and_budget_fit_keep_extra_fields_on_retained_records() {
        let mut json = legacy_plugin_data();
        json["future_clip_field"] = serde_json::json!({"nested": [1, null, "value"]});
        json["markers"][0]["future_marker_field"] = serde_json::json!("marker value");
        json["intervals"][0]["future_interval_field"] = serde_json::json!([true, false]);
        let data: PluginDataV1 = serde_json::from_value(json.clone()).unwrap();
        let mut cropped = crop_plugin_data_v1(&data, 1.0, 3.0);
        let mut low_priority_marker = cropped.markers[0].clone();
        low_priority_marker.id = "shed-me".into();
        low_priority_marker.importance = 0;
        cropped.markers.push(low_priority_marker);
        let mut clip = crate::MarkerLog::new().clip_markers(1.0, 3.0);
        clip.plugin_data = Some(encode_plugin_data_v1(&cropped).unwrap());
        let budget = PluginDataBudget {
            max_markers: 1,
            ..Default::default()
        };
        assert!(fit_plugin_data_to_budget(&mut clip, &budget).unwrap());

        let outcome: serde_json::Value =
            serde_json::from_str(clip.plugin_data.unwrap().get()).unwrap();
        assert_eq!(outcome["future_clip_field"], json["future_clip_field"]);
        assert_eq!(outcome["markers"][0]["id"], "m");
        assert_eq!(
            outcome["markers"][0]["future_marker_field"],
            json["markers"][0]["future_marker_field"]
        );
        assert_eq!(
            outcome["intervals"][0]["future_interval_field"],
            json["intervals"][0]["future_interval_field"]
        );
    }

    #[test]
    fn trim_advances_the_wall_clock_start_and_preserves_match_id() {
        let mut json = legacy_plugin_data();
        json["recording_start_unix_ms"] = serde_json::json!(1_700_000_000_123_i64);
        json["match_id"] = serde_json::json!("match-42");
        let data: PluginDataV1 = serde_json::from_value(json).unwrap();
        let cropped = crop_plugin_data_v1(&data, 1.1256, 3.0);
        assert_eq!(cropped.recording_start_unix_ms, Some(1_700_000_001_249));
        assert_eq!(cropped.match_id.as_deref(), Some("match-42"));
    }

    #[test]
    fn trim_keeps_the_estimated_flag_on_clamped_closed_intervals() {
        for estimated in [false, true] {
            let mut json = legacy_plugin_data();
            json["intervals"][0]["estimated"] = serde_json::json!(estimated);
            let data: PluginDataV1 = serde_json::from_value(json).unwrap();
            let cropped = crop_plugin_data_v1(&data, 1.0, 3.0);
            let interval = &cropped.intervals[0];
            assert_eq!(interval.t_start_s, 0.0);
            assert_eq!(interval.t_end_s, Some(2.0));
            assert_eq!(interval.estimated, estimated);
        }
    }

    fn legacy_plugin_data() -> serde_json::Value {
        serde_json::json!({
            "schema_version": 1,
            "game_key": "cs2",
            "game_name": "Counter-Strike 2",
            "producer_id": "cs2",
            "producer_version": "1.0.0",
            "markers": [{
                "id": "m", "t_s": 2.0, "kind": "kill", "importance": 5,
                "involves_local_player": true
            }],
            "intervals": [{"id": "i", "t_start_s": 0.0, "t_end_s": 4.0, "title": "Round"}]
        })
    }

    #[test]
    fn parse_plugin_data_handles_absent_v1_future_and_malformed() {
        assert_eq!(parse_plugin_data(None), ParsedPluginData::Absent);

        let future = RawValue::from_string(r#"{"schema_version":99,"future":true}"#.into()).unwrap();
        assert_eq!(parse_plugin_data(Some(&future)), ParsedPluginData::Unsupported);

        let malformed_str = RawValue::from_string(r#""not-an-object""#.into()).unwrap();
        assert_eq!(parse_plugin_data(Some(&malformed_str)), ParsedPluginData::Unsupported);

        let malformed_v1 = RawValue::from_string(r#"{"schema_version":1,"game_key":123}"#.into()).unwrap();
        assert_eq!(parse_plugin_data(Some(&malformed_v1)), ParsedPluginData::Unsupported);

        let v1 = PluginDataV1 {
            schema_version: 1,
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
            partial: false,
            images: BTreeMap::new(),
            kinds: BTreeMap::from([("kill".into(), kill_kind())]),
            markers: Vec::new(),
            intervals: Vec::new(),
            metadata_groups: Vec::new(),
            card: None,
            facets: vec![StoredFacet {
                key: "map".into(),
                label: "Map".into(),
                value: "de_inferno".into(),
                value_label: "Inferno".into(),
            }],
            recording_start_unix_ms: None,
            match_id: None,
            extra: BTreeMap::new(),
        };
        let encoded = encode_plugin_data_v1(&v1).unwrap();
        assert_eq!(
            parse_plugin_data(Some(&encoded)),
            ParsedPluginData::V1(Box::new(v1))
        );
    }

    #[test]
    fn validate_recording_time_rejects_non_finite_negative_and_beyond_skew() {
        assert_eq!(validate_recording_time(None, 12.0, 12.0, 5.0).unwrap(), 12.0);
        assert_eq!(validate_recording_time(Some(14.5), 12.0, 12.0, 5.0).unwrap(), 14.5);
        assert!(validate_recording_time(Some(f64::NAN), 12.0, 12.0, 5.0).is_err());
        assert!(validate_recording_time(Some(f64::INFINITY), 12.0, 12.0, 5.0).is_err());
        assert!(validate_recording_time(Some(-0.1), 12.0, 12.0, 5.0).is_err());
        assert!(validate_recording_time(Some(17.1), 12.0, 12.0, 5.0).is_err());
    }

    #[test]
    fn plugin_marker_log_projects_ongoing_intervals_with_estimated_true_and_keeps_live_open() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[
                PluginLogOp::StartMatch,
                PluginLogOp::DefineKind {
                    id: "kill".into(),
                    def: kill_kind(),
                },
                // Round opened BEFORE clip start (t=5), still ongoing through [10, 20)
                PluginLogOp::UpsertInterval(PluginIntervalUpsert {
                    id: "round-1".into(),
                    t_start_recording_s: Some(5.0),
                    t_end_recording_s: FieldUpdate::Unchanged,
                    title: "Round 1".into(),
                    subtitle: FieldUpdate::Set("Inferno".into()),
                    image_ref: FieldUpdate::Unchanged,
                    badges: FieldUpdate::Unchanged,
                    stats: FieldUpdate::Unchanged,
                    url: FieldUpdate::Unchanged,
                    estimated: Some(false),
                    exportable: Some(true),
                }),
                // Round opened INSIDE clip (t=14), still ongoing through [10, 20)
                PluginLogOp::UpsertInterval(PluginIntervalUpsert {
                    id: "round-2".into(),
                    t_start_recording_s: Some(14.0),
                    t_end_recording_s: FieldUpdate::Unchanged,
                    title: "Round 2".into(),
                    subtitle: FieldUpdate::Unchanged,
                    image_ref: FieldUpdate::Unchanged,
                    badges: FieldUpdate::Unchanged,
                    stats: FieldUpdate::Unchanged,
                    url: FieldUpdate::Unchanged,
                    estimated: Some(false),
                    exportable: Some(true),
                }),
                // Marker at t=10 (included), t=20 (excluded — half-open [10, 20))
                PluginLogOp::UpsertMarker(sample_marker_upsert("m-start", Some(10.0), 7, true)),
                PluginLogOp::UpsertMarker(sample_marker_upsert("m-end", Some(20.0), 7, true)),
            ],
            20.0,
            20.0,
            5.0,
        );

        // Prune replay buffer front to t=10: ongoing open intervals must survive!
        log.retain_from_recording_offset(10.0);

        let snap = log.snapshot_plugin_data(10.0, 20.0, false).unwrap();
        assert_eq!(snap.markers.len(), 1);
        assert_eq!(snap.markers[0].id, "m-start");
        assert_eq!(snap.markers[0].t_s, 0.0);

        assert_eq!(snap.intervals.len(), 2);
        // Round 1 opened before clip -> clamped to [0, 10] with estimated: true
        assert_eq!(snap.intervals[0].id, "round-1");
        assert_eq!(snap.intervals[0].t_start_s, 0.0);
        assert_eq!(snap.intervals[0].t_end_s, Some(10.0));
        assert!(snap.intervals[0].estimated);
        // Round 2 opened inside clip at t=14 -> clamped to [4, 10] (NOT 0!) with estimated: true
        assert_eq!(snap.intervals[1].id, "round-2");
        assert_eq!(snap.intervals[1].t_start_s, 4.0);
        assert_eq!(snap.intervals[1].t_end_s, Some(10.0));
        assert!(snap.intervals[1].estimated);

        // Both intervals remain open in live log, so a later save [20, 30) still sees them.
        let later = log.snapshot_plugin_data(20.0, 30.0, false).unwrap();
        assert_eq!(later.intervals.len(), 2);
        assert_eq!(later.intervals[0].t_start_s, 0.0);
        assert_eq!(later.intervals[0].t_end_s, Some(10.0));
        assert!(later.intervals[0].estimated);

        // Host closing open intervals at session end sets t_end_s = Some(end_s) & estimated: true.
        log.close_open_intervals(25.0);
        let after_close = log.snapshot_plugin_data(20.0, 30.0, false).unwrap();
        assert_eq!(after_close.intervals[0].t_end_s, Some(5.0));
        assert!(after_close.intervals[0].estimated);
    }

    #[test]
    fn plugin_marker_log_supports_stable_id_upserts_omitted_vs_cleared_and_ordered_match_boundaries() {
        let mut log = PluginMarkerLog::new(cs2_meta());
        log.apply_ops(
            &[
                PluginLogOp::StartMatch,
                PluginLogOp::DefineKind {
                    id: "kill".into(),
                    def: kill_kind(),
                },
                PluginLogOp::UpsertMarker(sample_marker_upsert("k1", Some(5.0), 6, true)),
                PluginLogOp::UpsertInterval(PluginIntervalUpsert {
                    id: "m1-open".into(),
                    t_start_recording_s: Some(2.0),
                    t_end_recording_s: FieldUpdate::Unchanged,
                    title: "Match 1 Round".into(),
                    subtitle: FieldUpdate::Set("keep-unless-cleared".into()),
                    image_ref: FieldUpdate::Unchanged,
                    badges: FieldUpdate::Set(vec!["A".into()]),
                    stats: FieldUpdate::Unchanged,
                    url: FieldUpdate::Unchanged,
                    estimated: Some(false),
                    exportable: Some(true),
                }),
                PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
                    card: FieldUpdate::Set(CardSummary {
                        title: "Match 1".into(),
                        subtitle: Some("Inferno".into()),
                        icon_ref: None,
                        stats: Vec::new(),
                        search_text: "inferno".into(),
                    }),
                    metadata_groups: FieldUpdate::Set(vec![MetadataGroup::Stats {
                        title: "Match 1 Stats".into(),
                        stats: vec![PluginStat {
                            label: "K".into(),
                            value: "3".into(),
                        }],
                    }]),
                    facets: FieldUpdate::Set(vec![StoredFacet {
                        key: "map".into(),
                        label: "Map".into(),
                        value: "de_inferno".into(),
                        value_label: "Inferno".into(),
                    }]),
                    match_id: FieldUpdate::Unchanged,
                }),
            ],
            10.0,
            10.0,
            5.0,
        );

        // Upsert k1: omit actor (keeps "LocalPlayer"), clear target (becomes None), update label_override.
        // Update snapshot at t=12: omit card (keeps "Match 1"), clear metadata_groups.
        log.apply_ops(
            &[
                PluginLogOp::UpsertMarker(PluginMarkerUpsert {
                    id: "k1".into(),
                    t_recording_s: Some(5.5),
                    kind: "kill".into(),
                    label_override: FieldUpdate::Set("Headshot".into()),
                    actor: FieldUpdate::Unchanged,
                    target: FieldUpdate::Clear,
                    image_key: FieldUpdate::Unchanged,
                    target_image_key: FieldUpdate::Unchanged,
                    allegiance: FieldUpdate::Unchanged,
                    badges: FieldUpdate::Unchanged,
                    importance: Some(8),
                    involves_local_player: Some(true),
                    estimated: None,
                }),
                PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
                    card: FieldUpdate::Unchanged,
                    metadata_groups: FieldUpdate::Clear,
                    facets: FieldUpdate::Unchanged,
                    match_id: FieldUpdate::Unchanged,
                }),
            ],
            12.0,
            12.0,
            5.0,
        );

        // Single batch ordered [EndMatch, StartMatch] at t=20 closes m1-open with estimated: true,
        // then opens Match 2 with its own snapshot at t=20 (which must NOT bleed into [0, 15)!).
        log.apply_ops(
            &[
                PluginLogOp::EndMatch,
                PluginLogOp::StartMatch,
                PluginLogOp::UpdateSnapshot(PluginSnapshotUpdate {
                    card: FieldUpdate::Set(CardSummary {
                        title: "Match 2".into(),
                        subtitle: Some("Mirage".into()),
                        icon_ref: None,
                        stats: Vec::new(),
                        search_text: "mirage".into(),
                    }),
                    metadata_groups: FieldUpdate::Unchanged,
                    facets: FieldUpdate::Set(vec![StoredFacet {
                        key: "map".into(),
                        label: "Map".into(),
                        value: "de_mirage".into(),
                        value_label: "Mirage".into(),
                    }]),
                    match_id: FieldUpdate::Unchanged,
                }),
            ],
            20.0,
            20.0,
            5.0,
        );

        // Clip ending at t=11 sees Match 1 snapshot BEFORE metadata_groups was cleared at t=12.
        let early = log.snapshot_plugin_data(0.0, 11.0, false).unwrap();
        assert_eq!(early.markers.len(), 1);
        assert_eq!(early.markers[0].t_s, 5.5);
        assert_eq!(early.markers[0].actor.as_deref(), Some("LocalPlayer"));
        assert_eq!(early.markers[0].target, None);
        assert_eq!(early.markers[0].label_override.as_deref(), Some("Headshot"));
        assert_eq!(early.card.as_ref().unwrap().title, "Match 1");
        assert_eq!(early.metadata_groups.len(), 1);

        // Clip ending at t=15 sees Match 1 snapshot with metadata_groups cleared and card preserved.
        let mid = log.snapshot_plugin_data(0.0, 15.0, false).unwrap();
        assert_eq!(mid.card.as_ref().unwrap().title, "Match 1");
        assert!(mid.metadata_groups.is_empty());

        // Clip spanning match boundary [10, 25) gets Match 2 snapshot active at end_s=25,
        // and m1-open closed at t=20 (clip offset 10.0) with estimated: true.
        let spanning = log.snapshot_plugin_data(10.0, 25.0, false).unwrap();
        assert_eq!(spanning.card.as_ref().unwrap().title, "Match 2");
        assert_eq!(spanning.facets[0].value, "de_mirage");
        assert_eq!(spanning.intervals.len(), 1);
        assert_eq!(spanning.intervals[0].id, "m1-open");
        assert_eq!(spanning.intervals[0].t_start_s, 0.0);
        assert_eq!(spanning.intervals[0].t_end_s, Some(10.0));
        assert!(spanning.intervals[0].estimated);
    }

    #[test]
    fn crop_plugin_data_v1_handles_point_intervals_facets_and_drops_whole_match_card_and_metadata() {
        let v1 = PluginDataV1 {
            schema_version: 1,
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
            partial: false,
            images: BTreeMap::new(),
            kinds: BTreeMap::from([
                ("kill".into(), kill_kind()),
                (
                    "unused".into(),
                    MarkerKindDef {
                        category: "objective".into(),
                        label: "Unused".into(),
                        glyph: "star".into(),
                        icon_ref: None,
                    },
                ),
            ]),
            markers: vec![
                PluginMarker {
                    id: "in".into(),
                    t_s: 12.0,
                    kind: "kill".into(),
                    label_override: None,
                    actor: Some("Me".into()),
                    target: None,
                    image_key: None,
                    target_image_key: None,
                    allegiance: None,
                    badges: Vec::new(),
                    importance: 7,
                    involves_local_player: true,
                    estimated: false,
                    extra: BTreeMap::new(),
                },
                PluginMarker {
                    id: "at-end".into(),
                    t_s: 20.0,
                    kind: "unused".into(),
                    label_override: None,
                    actor: None,
                    target: None,
                    image_key: None,
                    target_image_key: None,
                    allegiance: None,
                    badges: Vec::new(),
                    importance: 5,
                    involves_local_player: true,
                    estimated: false,
                    extra: BTreeMap::new(),
                },
            ],
            intervals: vec![
                PluginInterval {
                    id: "closed-overlap".into(),
                    t_start_s: 5.0,
                    t_end_s: Some(25.0),
                    title: "Round 1".into(),
                    subtitle: None,
                    image_ref: None,
                    badges: Vec::new(),
                    stats: Vec::new(),
                    url: None,
                    estimated: false,
                    exportable: true,
                    extra: BTreeMap::new(),
                },
                PluginInterval {
                    id: "point-in".into(),
                    t_start_s: 15.0,
                    t_end_s: None,
                    title: "Point Inside".into(),
                    subtitle: None,
                    image_ref: None,
                    badges: Vec::new(),
                    stats: Vec::new(),
                    url: None,
                    estimated: false,
                    exportable: false,
                    extra: BTreeMap::new(),
                },
                PluginInterval {
                    id: "point-out".into(),
                    t_start_s: 20.0,
                    t_end_s: None,
                    title: "Point At End".into(),
                    subtitle: None,
                    image_ref: None,
                    badges: Vec::new(),
                    stats: Vec::new(),
                    url: None,
                    estimated: false,
                    exportable: false,
                    extra: BTreeMap::new(),
                },
            ],
            metadata_groups: vec![MetadataGroup::Stats {
                title: "Whole Match".into(),
                stats: vec![PluginStat {
                    label: "Score".into(),
                    value: "13-9".into(),
                }],
            }],
            card: Some(CardSummary {
                title: "Whole Match Card".into(),
                subtitle: None,
                icon_ref: None,
                stats: Vec::new(),
                search_text: String::new(),
            }),
            facets: vec![StoredFacet {
                key: "map".into(),
                label: "Map".into(),
                value: "de_inferno".into(),
                value_label: "Inferno".into(),
            }],
            recording_start_unix_ms: None,
            match_id: None,
            extra: BTreeMap::new(),
        };

        let cropped = crop_plugin_data_v1(&v1, 10.0, 20.0);
        assert_eq!(cropped.game_key, "cs2");
        assert_eq!(cropped.game_name, "Counter-Strike 2");
        assert_eq!(cropped.producer_id, "cs2");
        assert_eq!(cropped.facets.len(), 1);
        assert!(cropped.card.is_none(), "whole-match card must be dropped on trim");
        assert!(
            cropped.metadata_groups.is_empty(),
            "whole-match metadata_groups must be dropped on trim"
        );
        assert_eq!(cropped.markers.len(), 1);
        assert_eq!(cropped.markers[0].id, "in");
        assert_eq!(cropped.markers[0].t_s, 2.0);
        assert!(cropped.kinds.contains_key("kill"));
        assert!(!cropped.kinds.contains_key("unused"));
        assert_eq!(cropped.intervals.len(), 2);
        assert_eq!(cropped.intervals[0].id, "closed-overlap");
        assert_eq!(cropped.intervals[0].t_start_s, 0.0);
        assert_eq!(cropped.intervals[0].t_end_s, Some(10.0));
        assert_eq!(cropped.intervals[1].id, "point-in");
        assert_eq!(cropped.intervals[1].t_start_s, 5.0);
        assert_eq!(cropped.intervals[1].t_end_s, None);
    }

    #[test]
    fn fit_plugin_data_to_budget_sheds_non_local_first_enforces_count_caps_and_preserves_core() {
        let mut v1 = PluginDataV1 {
            schema_version: 1,
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
            partial: false,
            images: BTreeMap::new(),
            kinds: BTreeMap::from([("kill".into(), kill_kind())]),
            markers: vec![
                PluginMarker {
                    id: "non-local-high".into(),
                    t_s: 1.0,
                    kind: "kill".into(),
                    label_override: None,
                    actor: Some("Other".into()),
                    target: None,
                    image_key: None,
                    target_image_key: None,
                    allegiance: None,
                    badges: Vec::new(),
                    importance: 9,
                    involves_local_player: false,
                    estimated: false,
                    extra: BTreeMap::new(),
                },
                PluginMarker {
                    id: "local-low".into(),
                    t_s: 2.0,
                    kind: "kill".into(),
                    label_override: None,
                    actor: Some("Me".into()),
                    target: None,
                    image_key: None,
                    target_image_key: None,
                    allegiance: None,
                    badges: Vec::new(),
                    importance: 3,
                    involves_local_player: true,
                    estimated: false,
                    extra: BTreeMap::new(),
                },
                PluginMarker {
                    id: "local-high".into(),
                    t_s: 3.0,
                    kind: "kill".into(),
                    label_override: None,
                    actor: Some("Me".into()),
                    target: None,
                    image_key: None,
                    target_image_key: None,
                    allegiance: None,
                    badges: Vec::new(),
                    importance: 9,
                    involves_local_player: true,
                    estimated: false,
                    extra: BTreeMap::new(),
                },
            ],
            intervals: Vec::new(),
            metadata_groups: Vec::new(),
            card: None,
            facets: Vec::new(),
            recording_start_unix_ms: None,
            match_id: None,
            extra: BTreeMap::new(),
        };

        let mut clip = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: vec![ClipAudioTrack {
                id: "playback:0".into(),
                track_index: 0,
                label: "Game".into(),
                kind: None,
            }],
            selected_audio_track_ids: Some(Vec::new()),
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: vec![ClipBookmark { t_s: 4.5 }],
            plugin_data: Some(encode_plugin_data_v1(&v1).unwrap()),
        };

        // Count cap = 2 markers -> must shed non-local marker first and set partial: true.
        let count_budget = PluginDataBudget {
            max_markers: 2,
            ..PluginDataBudget::default()
        };
        assert!(fit_plugin_data_to_budget(&mut clip, &count_budget).unwrap());
        let ParsedPluginData::V1(after_count) = parse_plugin_data(clip.plugin_data.as_deref()) else {
            panic!("expected V1 plugin_data");
        };
        assert!(after_count.partial, "any shedding must set partial: true");
        let remaining_ids: Vec<&str> = after_count.markers.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(remaining_ids, vec!["local-low", "local-high"]);

        // Tight total sidecar cap where core payload leaves zero room for plugin_data ->
        // drops plugin_data completely while preserving bookmark and explicit audio mute!
        v1.markers.clear();
        clip.plugin_data = Some(encode_plugin_data_v1(&v1).unwrap());
        let core_only_bytes = {
            let mut probe = clip.clone();
            probe.plugin_data = None;
            serde_json::to_vec_pretty(&probe).unwrap().len()
        };
        let tight_budget = PluginDataBudget {
            max_total_sidecar_bytes: core_only_bytes + 16,
            ..PluginDataBudget::default()
        };
        assert!(fit_plugin_data_to_budget(&mut clip, &tight_budget).unwrap());
        assert!(clip.plugin_data.is_none());
        assert_eq!(clip.selected_audio_track_ids, Some(Vec::new()));
        assert_eq!(clip.bookmarks, vec![ClipBookmark { t_s: 4.5 }]);
        assert!(serde_json::to_vec_pretty(&clip).unwrap().len() <= tight_budget.max_total_sidecar_bytes);
    }

    #[test]
    fn budget_fitting_sheds_optional_images_before_deleting_markers() {
        let mut images = BTreeMap::new();
        let mut markers = Vec::new();
        for i in 0..6 {
            let key = format!("img_{i:02}");
            images.insert(key.clone(), format!("https://cdn.example.com/{}/icon.png", "a".repeat(200)));
            markers.push(PluginMarker {
                id: format!("m-{i}"),
                t_s: i as f64 + 1.0,
                kind: "kill".into(),
                label_override: None,
                actor: Some("Me".into()),
                target: Some("Enemy".into()),
                image_key: Some(key),
                target_image_key: None,
                allegiance: Some(MarkerAllegiance::Friendly),
                badges: Vec::new(),
                importance: 5,
                involves_local_player: true,
                estimated: false,
                extra: BTreeMap::new(),
            });
        }
        let v1 = PluginDataV1 {
            schema_version: PLUGIN_DATA_SCHEMA_VERSION_V1,
            game_key: "cs2".into(),
            game_name: "Counter-Strike 2".into(),
            producer_id: "cs2".into(),
            producer_version: "1.0.0".into(),
            partial: false,
            kinds: BTreeMap::from([("kill".into(), kill_kind())]),
            images,
            markers,
            intervals: Vec::new(),
            metadata_groups: Vec::new(),
            card: None,
            facets: Vec::new(),
            recording_start_unix_ms: None,
            match_id: None,
            extra: BTreeMap::new(),
        };
        let mut without_images = v1.clone();
        without_images.images.clear();
        without_images.partial = true;
        let bytes_without_images = encode_plugin_data_v1(&without_images).unwrap().get().len();
        let bytes_with_images = encode_plugin_data_v1(&v1).unwrap().get().len();
        assert!(bytes_with_images > bytes_without_images + 1000);

        let mut clip = ClipMarkers {
            recording_start_s: 0.0,
            duration_s: 10.0,
            player_summary: None,
            audio_tracks: Vec::new(),
            selected_audio_track_ids: None,
            plays: Vec::new(),
            markers: Vec::new(),
            league_inputs: Vec::new(),
            bookmarks: Vec::new(),
            plugin_data: Some(encode_plugin_data_v1(&v1).unwrap()),
        };

        // Budget fits all 6 markers + partial artwork, but not all 6 long image URLs.
        let budget = PluginDataBudget {
            max_plugin_bytes: bytes_without_images + 500,
            ..PluginDataBudget::default()
        };
        assert!(fit_plugin_data_to_budget(&mut clip, &budget).unwrap());
        let ParsedPluginData::V1(fitted) = parse_plugin_data(clip.plugin_data.as_deref()) else {
            panic!("expected V1 plugin_data");
        };
        assert!(fitted.partial);
        assert_eq!(fitted.markers.len(), 6, "artwork pressure must not drop any markers");
        assert!(fitted.images.len() < 6, "optional images should be shed first");
    }
}
