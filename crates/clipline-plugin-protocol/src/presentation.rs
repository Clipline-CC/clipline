//! Typed, validated declarative presentation schema shared by native
//! (`GameProfileManifest`) and worker-hosted (`WorkerPluginManifest`) plugins.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::ids::{CS2_ID, LEAGUE_OF_LEGENDS_ID, OSU_ID};
use crate::urls::validate_external_https_url;

/// Host-assigned provenance of a plugin manifest. Trust is NEVER inferred from
/// `manifest.id`; the host assigns provenance based on where the package came
/// from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginTrust {
    /// Compiled-in native host integration (League, osu!).
    FirstPartyNative,
    /// First-party worker plugin bundled inside the Clipline binary (bundled CS2).
    BundledFirstParty,
    /// Local Developer Mode folder loaded from disk. Never trusted with native
    /// workflows, native status providers, native/review bindings, or secrets.
    LocalUnreviewed,
}

/// Host-assigned per-integration capability allowlist for privileged
/// declarative presentation hooks. Even trusted first-party integrations only
/// receive the capabilities assigned to their specific integration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPresentationCapabilities {
    pub status_providers: &'static [&'static str],
    pub workflow_actions: &'static [&'static str],
    pub binding_prefixes: &'static [&'static str],
    pub allow_review_bindings: bool,
    pub allow_secret_controls: bool,
    pub reserved_tab_ids: &'static [&'static str],
}

pub const HOST_RESERVED_CS2_GSI_TAB_ID: &str = "cs2_gsi";
pub const HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID: &str = "plugin_connection";
pub const HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID: &str = "plugin_log_source";

impl HostPresentationCapabilities {
    /// Capabilities for any `LocalUnreviewed` plugin: zero native privileges,
    /// and `"cs2_gsi"` tab ID reserved for host-injected Setup UI.
    pub const fn none_for_local() -> Self {
        Self {
            status_providers: &[],
            workflow_actions: &[],
            binding_prefixes: &[],
            allow_review_bindings: false,
            allow_secret_controls: false,
            reserved_tab_ids: &[
                HOST_RESERVED_CS2_GSI_TAB_ID,
                HOST_RESERVED_PLUGIN_CONNECTION_TAB_ID,
                HOST_RESERVED_PLUGIN_LOG_SOURCE_TAB_ID,
            ],
        }
    }

    /// Host-assigned capabilities for a known first-party or bundled
    /// integration. Unknown IDs receive zero native privileges.
    pub fn for_first_party(id: &str) -> Self {
        match id {
            LEAGUE_OF_LEGENDS_ID => Self {
                status_providers: &[],
                workflow_actions: &[],
                binding_prefixes: &["league."],
                allow_review_bindings: true,
                allow_secret_controls: false,
                reserved_tab_ids: &[],
            },
            OSU_ID => Self {
                status_providers: &["osu_api_status"],
                workflow_actions: &[
                    "osu_account_save",
                    "osu_account_save_and_test",
                    "osu_open_setup_guide",
                ],
                binding_prefixes: &["osu."],
                allow_review_bindings: true,
                allow_secret_controls: true,
                reserved_tab_ids: &[],
            },
            CS2_ID => Self {
                status_providers: &["cs2_gsi_status"],
                workflow_actions: &[
                    "cs2_gsi_install",
                    "cs2_gsi_browse_folder",
                    "cs2_gsi_rebind",
                    "cs2_gsi_remove",
                    "cs2_gsi_prompt_on_enable",
                ],
                binding_prefixes: &["cs2_gsi."],
                allow_review_bindings: true,
                allow_secret_controls: false,
                reserved_tab_ids: &[],
            },
            _ => Self::none_for_local(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PresentationManifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_dragon: Option<DataDragonPresentation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marker_kinds: BTreeMap<String, MarkerKindPresentation>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub marker_categories: BTreeMap<String, MarkerCategoryPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gallery: Option<GalleryPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_rail: Option<EventRailPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_blocks: Option<PlayBlocksPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_rail: Option<PlayRailPresentation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_panel: Option<MetadataPanelPresentation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub search_facets: Vec<SearchFacetDescriptor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_enable_workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_notice_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings_tabs: Vec<SettingsTabDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DataDragonPresentation {
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkerKindPresentation {
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    /// Host-owned SVG glyph registry name (distinct from short text `glyph`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rail: Option<MarkerKindRailPresentation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkerKindRailPresentation {
    pub layout: String,
    pub allegiance: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkerCategoryPresentation {
    pub singular: String,
    pub plural: String,
    pub glyph: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GalleryPresentation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_session_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<GalleryCardPresentation>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GalleryCardPresentation {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_format: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventRailPresentation {
    pub enabled: bool,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub icons: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actor_icons: Vec<ActorIconPresentation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActorIconPresentation {
    pub prefix: String,
    pub name: String,
    pub asset: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlayBlocksPresentation {
    pub enabled: bool,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlayRailPresentation {
    pub enabled: bool,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetadataPanelPresentation {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchFacetDescriptor {
    pub key: String,
    pub prefixes: Vec<String>,
    pub chip_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub values: Vec<SearchFacetValueDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchFacetValueDescriptor {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettingsTabDescriptor {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<SettingsControlDescriptor>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SettingsControlKind {
    Toggle,
    CheckboxGroup,
    Select,
    Text,
    Secret,
    InfoList,
    FormGroup,
    WorkflowAction,
    HelpLink,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SettingsControlDescriptor {
    #[serde(rename = "type")]
    pub kind: SettingsControlKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub label_when: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder_when_set: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autocomplete: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aria_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SettingsSelectOption>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<SettingsCheckboxSection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<SettingsControlDescriptor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsCheckboxSection {
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<SettingsCheckboxItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsCheckboxItem {
    pub binding: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SettingsSelectOption {
    pub value: String,
    pub label: String,
}

impl PresentationManifest {
    /// Validate declarative UI safety and host-assigned capability ownership.
    ///
    /// - Rejects raw HTML/SVG markup (`<` / `>`) in display and icon/glyph fields.
    /// - Requires `https://`-only public URLs for `help_link`.
    /// - Rejects `secret` controls bound to `config.*` (worker config is plaintext).
    /// - Authorizes native status providers, native workflows, native/review
    ///   bindings, and secret controls ONLY when BOTH `trust` is
    ///   first-party/bundled AND `caps` grants that specific capability.
    /// - For `PluginTrust::LocalUnreviewed`, unconditionally denies all native
    ///   privileges and reserves the `"cs2_gsi"` settings tab ID.
    pub fn validate(
        &self,
        plugin_id: &str,
        trust: PluginTrust,
        caps: &HostPresentationCapabilities,
    ) -> Result<(), String> {
        let effective_caps = match trust {
            PluginTrust::LocalUnreviewed => HostPresentationCapabilities::none_for_local(),
            PluginTrust::FirstPartyNative | PluginTrust::BundledFirstParty => caps.clone(),
        };

        if let Some(dd) = &self.data_dragon {
            if dd.version.trim().is_empty()
                || !dd
                    .version
                    .split('.')
                    .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(format!(
                    "plugin '{plugin_id}' has invalid data_dragon.version {:?}",
                    dd.version
                ));
            }
        }

        for (kind_id, kind) in &self.marker_kinds {
            reject_markup(kind_id, "marker_kinds key", plugin_id)?;
            reject_markup(&kind.category, "marker_kinds.category", plugin_id)?;
            if let Some(icon) = kind.icon.as_deref() {
                reject_markup(icon, "marker_kinds.icon", plugin_id)?;
            }
            if let Some(glyph) = kind.glyph.as_deref() {
                reject_markup(glyph, "marker_kinds.glyph", plugin_id)?;
            }
            if let Some(glyph_icon) = kind.glyph_icon.as_deref() {
                reject_markup(glyph_icon, "marker_kinds.glyph_icon", plugin_id)?;
            }
        }

        for (cat_id, cat) in &self.marker_categories {
            reject_markup(cat_id, "marker_categories key", plugin_id)?;
            reject_markup(&cat.singular, "marker_categories.singular", plugin_id)?;
            reject_markup(&cat.plural, "marker_categories.plural", plugin_id)?;
            reject_markup(&cat.glyph, "marker_categories.glyph", plugin_id)?;
        }

        if let Some(rail) = &self.event_rail {
            reject_markup(&rail.title, "event_rail.title", plugin_id)?;
            for (k, icon) in &rail.icons {
                reject_markup(k, "event_rail.icons key", plugin_id)?;
                reject_markup(icon, "event_rail.icons value", plugin_id)?;
            }
            for actor in &rail.actor_icons {
                reject_markup(&actor.name, "event_rail.actor_icons.name", plugin_id)?;
                reject_markup(&actor.asset, "event_rail.actor_icons.asset", plugin_id)?;
            }
        }

        if let Some(rail) = &self.play_rail {
            reject_markup(&rail.title, "play_rail.title", plugin_id)?;
        }

        let mut facet_keys = HashSet::new();
        for facet in &self.search_facets {
            if facet.key.trim().is_empty() || !facet_keys.insert(facet.key.as_str()) {
                return Err(format!(
                    "plugin '{plugin_id}' has empty or duplicate search_facets key {:?}",
                    facet.key
                ));
            }
            reject_markup(&facet.key, "search_facets.key", plugin_id)?;
            if facet.chip_label.trim().is_empty() {
                return Err(format!(
                    "plugin '{plugin_id}' search facet {:?} requires chip_label",
                    facet.key
                ));
            }
            reject_markup(&facet.chip_label, "search_facets.chip_label", plugin_id)?;
            if let Some(hint) = facet.hint.as_deref() {
                reject_markup(hint, "search_facets.hint", plugin_id)?;
            }
            if facet.prefixes.is_empty() {
                return Err(format!(
                    "plugin '{plugin_id}' search facet {:?} requires at least one prefix",
                    facet.key
                ));
            }
            for prefix in &facet.prefixes {
                let p = prefix.trim();
                if p.is_empty() || p.contains(':') || p.bytes().any(|b| b.is_ascii_control()) {
                    return Err(format!(
                        "plugin '{plugin_id}' has invalid search facet prefix {prefix:?}"
                    ));
                }
                reject_markup(p, "search_facets.prefix", plugin_id)?;
            }
            for val in &facet.values {
                reject_markup(&val.value, "search_facets.values.value", plugin_id)?;
                reject_markup(&val.label, "search_facets.values.label", plugin_id)?;
            }
        }

        if let Some(workflow) = self.on_enable_workflow.as_deref() {
            validate_workflow_action_ownership(plugin_id, workflow, trust, &effective_caps)?;
        }
        if let Some(provider) = self.row_notice_provider.as_deref() {
            validate_status_provider_ownership(plugin_id, provider, trust, &effective_caps)?;
        }

        let mut tab_ids = HashSet::new();
        for tab in &self.settings_tabs {
            if tab.id.trim().is_empty() || !tab_ids.insert(tab.id.as_str()) {
                return Err(format!(
                    "plugin '{plugin_id}' has empty or duplicate settings_tabs id {:?}",
                    tab.id
                ));
            }
            if effective_caps
                .reserved_tab_ids
                .iter()
                .any(|reserved| tab.id.eq_ignore_ascii_case(reserved))
            {
                return Err(format!(
                    "plugin '{plugin_id}' cannot declare host-reserved settings tab id {:?}",
                    tab.id
                ));
            }
            if tab.label.trim().is_empty() {
                return Err(format!(
                    "plugin '{plugin_id}' settings tab {:?} requires label",
                    tab.id
                ));
            }
            reject_markup(&tab.label, "settings_tabs.label", plugin_id)?;
            if let Some(provider) = tab.status_provider.as_deref() {
                validate_status_provider_ownership(plugin_id, provider, trust, &effective_caps)?;
            }
            for control in &tab.controls {
                validate_settings_control(plugin_id, control, trust, &effective_caps, 0)?;
            }
        }

        Ok(())
    }
}

fn reject_markup(value: &str, field: &str, plugin_id: &str) -> Result<(), String> {
    if value.contains('<') || value.contains('>') {
        return Err(format!(
            "plugin '{plugin_id}' {field} must not contain raw HTML/SVG markup"
        ));
    }
    Ok(())
}

fn validate_status_provider_ownership(
    plugin_id: &str,
    provider: &str,
    trust: PluginTrust,
    caps: &HostPresentationCapabilities,
) -> Result<(), String> {
    if trust == PluginTrust::LocalUnreviewed {
        return Err(format!(
            "local plugin '{plugin_id}' cannot reference native status provider {provider:?}"
        ));
    }
    if !caps.status_providers.contains(&provider) {
        return Err(format!(
            "plugin '{plugin_id}' is not authorized to use status provider {provider:?}"
        ));
    }
    Ok(())
}

fn validate_workflow_action_ownership(
    plugin_id: &str,
    action: &str,
    trust: PluginTrust,
    caps: &HostPresentationCapabilities,
) -> Result<(), String> {
    if trust == PluginTrust::LocalUnreviewed {
        return Err(format!(
            "local plugin '{plugin_id}' cannot invoke native workflow action {action:?}"
        ));
    }
    if !caps.workflow_actions.contains(&action) {
        return Err(format!(
            "plugin '{plugin_id}' is not authorized to invoke workflow action {action:?}"
        ));
    }
    Ok(())
}

fn validate_binding(
    plugin_id: &str,
    binding: &str,
    kind: SettingsControlKind,
    trust: PluginTrust,
    caps: &HostPresentationCapabilities,
) -> Result<(), String> {
    if let Some(config_key) = binding.strip_prefix("config.") {
        if kind == SettingsControlKind::Secret {
            return Err(format!(
                "plugin '{plugin_id}' cannot bind secret control to plaintext {binding:?}"
            ));
        }
        if config_key.is_empty()
            || config_key.len() > 64
            || !config_key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(format!(
                "plugin '{plugin_id}' has invalid config binding {binding:?}"
            ));
        }
        return Ok(());
    }

    if trust == PluginTrust::LocalUnreviewed {
        return Err(format!(
            "local plugin '{plugin_id}' may only bind config.* fields, not {binding:?}"
        ));
    }

    if binding.starts_with("review.") {
        if !caps.allow_review_bindings {
            return Err(format!(
                "plugin '{plugin_id}' is not authorized to bind {binding:?}"
            ));
        }
        if kind == SettingsControlKind::Secret {
            return Err(format!(
                "plugin '{plugin_id}' cannot bind secret control to {binding:?}"
            ));
        }
        return Ok(());
    }

    if !caps
        .binding_prefixes
        .iter()
        .any(|prefix| binding.starts_with(prefix))
    {
        return Err(format!(
            "plugin '{plugin_id}' is not authorized to bind {binding:?}"
        ));
    }
    Ok(())
}

fn validate_settings_control(
    plugin_id: &str,
    control: &SettingsControlDescriptor,
    trust: PluginTrust,
    caps: &HostPresentationCapabilities,
    depth: usize,
) -> Result<(), String> {
    if depth > 3 {
        return Err(format!(
            "plugin '{plugin_id}' settings_tabs controls exceed max nesting depth"
        ));
    }
    if let Some(label) = control.label.as_deref() {
        reject_markup(label, "settings_tabs.control.label", plugin_id)?;
    }
    if let Some(desc) = control.description.as_deref() {
        reject_markup(desc, "settings_tabs.control.description", plugin_id)?;
    }
    if let Some(placeholder) = control.placeholder.as_deref() {
        reject_markup(placeholder, "settings_tabs.control.placeholder", plugin_id)?;
    }
    if let Some(placeholder) = control.placeholder_when_set.as_deref() {
        reject_markup(
            placeholder,
            "settings_tabs.control.placeholder_when_set",
            plugin_id,
        )?;
    }
    if let Some(aria) = control.aria_label.as_deref() {
        reject_markup(aria, "settings_tabs.control.aria_label", plugin_id)?;
    }
    if let Some(variant) = control.variant.as_deref() {
        reject_markup(variant, "settings_tabs.control.variant", plugin_id)?;
    }
    if let Some(pred) = control.visible_when.as_deref() {
        reject_markup(pred, "settings_tabs.control.visible_when", plugin_id)?;
    }
    for (pred, label) in &control.label_when {
        reject_markup(pred, "settings_tabs.control.label_when key", plugin_id)?;
        reject_markup(label, "settings_tabs.control.label_when value", plugin_id)?;
    }
    if control.kind == SettingsControlKind::Secret
        && (trust == PluginTrust::LocalUnreviewed || !caps.allow_secret_controls)
    {
        return Err(format!(
            "plugin '{plugin_id}' cannot declare secret controls"
        ));
    }
    if let Some(binding) = control.binding.as_deref() {
        validate_binding(plugin_id, binding, control.kind, trust, caps)?;
    }
    if let Some(action) = control.workflow_action.as_deref() {
        validate_workflow_action_ownership(plugin_id, action, trust, caps)?;
    }
    if control.kind == SettingsControlKind::WorkflowAction && control.workflow_action.is_none() {
        return Err(format!(
            "plugin '{plugin_id}' workflow_action control requires workflow_action id"
        ));
    }
    if control.kind == SettingsControlKind::HelpLink {
        let Some(href) = control.href.as_deref() else {
            return Err(format!(
                "plugin '{plugin_id}' help_link control requires https:// href"
            ));
        };
        if validate_external_https_url(href).is_none() {
            return Err(format!(
                "plugin '{plugin_id}' help_link href must be a valid https:// URL: {href:?}"
            ));
        }
    }
    for opt in &control.options {
        reject_markup(&opt.label, "settings_tabs.option.label", plugin_id)?;
    }
    for section in &control.sections {
        reject_markup(&section.label, "settings_tabs.section.label", plugin_id)?;
        for item in &section.items {
            reject_markup(&item.label, "settings_tabs.section.item.label", plugin_id)?;
            validate_binding(
                plugin_id,
                &item.binding,
                SettingsControlKind::Toggle,
                trust,
                caps,
            )?;
        }
    }
    for item in &control.items {
        if let Some(text) = item.as_str() {
            reject_markup(text, "settings_tabs.item", plugin_id)?;
        } else if let Some(obj) = item.as_object() {
            if let Some(label) = obj.get("label").and_then(|v| v.as_str()) {
                reject_markup(label, "settings_tabs.item.label", plugin_id)?;
            }
            if let Some(binding) = obj.get("binding").and_then(|v| v.as_str()) {
                validate_binding(
                    plugin_id,
                    binding,
                    SettingsControlKind::Toggle,
                    trust,
                    caps,
                )?;
            }
        }
    }
    for child in &control.controls {
        validate_settings_control(plugin_id, child, trust, caps, depth + 1)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_presentation_cannot_claim_host_connection_or_log_source_tabs() {
        for id in ["plugin_connection", "plugin_log_source"] {
            let presentation: PresentationManifest = serde_json::from_value(serde_json::json!({
                "settings_tabs": [{ "id": id, "label": "Spoofed host tab", "controls": [] }]
            })).unwrap();
            let error = presentation.validate(
                "my_cs2", PluginTrust::LocalUnreviewed, &HostPresentationCapabilities::none_for_local(),
            ).unwrap_err();
            assert!(error.contains("reserved") && error.contains(id), "{error}");
        }
    }

    #[test]
    fn local_unreviewed_trust_denies_all_native_privileges_even_with_cs2_id_or_caps() {
        let cs2_caps = HostPresentationCapabilities::for_first_party(CS2_ID);

        let with_workflow: PresentationManifest = serde_json::from_value(serde_json::json!({
            "on_enable_workflow": "cs2_gsi_prompt_on_enable"
        }))
        .unwrap();
        assert!(with_workflow
            .validate(CS2_ID, PluginTrust::LocalUnreviewed, &cs2_caps)
            .is_err());

        let with_notice: PresentationManifest = serde_json::from_value(serde_json::json!({
            "row_notice_provider": "cs2_gsi_status"
        }))
        .unwrap();
        assert!(with_notice
            .validate(CS2_ID, PluginTrust::LocalUnreviewed, &cs2_caps)
            .is_err());

        let with_reserved_tab: PresentationManifest = serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "cs2_gsi",
                "label": "Fake Setup",
                "controls": []
            }]
        }))
        .unwrap();
        assert!(with_reserved_tab
            .validate("my_cs2", PluginTrust::LocalUnreviewed, &HostPresentationCapabilities::none_for_local())
            .is_err());

        let with_secret: PresentationManifest = serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "options",
                "label": "Options",
                "controls": [{
                    "type": "secret",
                    "label": "Token"
                }]
            }]
        }))
        .unwrap();
        assert!(with_secret
            .validate("my_cs2", PluginTrust::LocalUnreviewed, &HostPresentationCapabilities::for_first_party(OSU_ID))
            .is_err());

        let with_native_binding: PresentationManifest = serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "options",
                "label": "Options",
                "controls": [{
                    "type": "toggle",
                    "binding": "cs2_gsi.port",
                    "label": "Port"
                }]
            }]
        }))
        .unwrap();
        assert!(with_native_binding
            .validate(CS2_ID, PluginTrust::LocalUnreviewed, &cs2_caps)
            .is_err());

        // Non-secret config.* controls + https help_link are allowed.
        let valid_local: PresentationManifest = serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "options",
                "label": "Options",
                "controls": [
                    {
                        "type": "toggle",
                        "binding": "config.track_clutches",
                        "label": "Track clutches"
                    },
                    {
                        "type": "help_link",
                        "label": "Docs",
                        "href": "https://example.com/docs"
                    }
                ]
            }]
        }))
        .unwrap();
        assert!(valid_local
            .validate(
                "my_cs2",
                PluginTrust::LocalUnreviewed,
                &HostPresentationCapabilities::none_for_local()
            )
            .is_ok());
    }

    #[test]
    fn first_party_capabilities_preserve_cross_game_denial() {
        let osu_workflow: PresentationManifest = serde_json::from_value(serde_json::json!({
            "settings_tabs": [{
                "id": "bad",
                "label": "Bad",
                "controls": [{
                    "type": "workflow_action",
                    "label": "Steal osu",
                    "workflow_action": "osu_account_save"
                }]
            }]
        }))
        .unwrap();

        assert!(osu_workflow
            .validate(
                CS2_ID,
                PluginTrust::BundledFirstParty,
                &HostPresentationCapabilities::for_first_party(CS2_ID)
            )
            .is_err());
        assert!(osu_workflow
            .validate(
                LEAGUE_OF_LEGENDS_ID,
                PluginTrust::FirstPartyNative,
                &HostPresentationCapabilities::for_first_party(LEAGUE_OF_LEGENDS_ID)
            )
            .is_err());
        assert!(osu_workflow
            .validate(
                OSU_ID,
                PluginTrust::FirstPartyNative,
                &HostPresentationCapabilities::for_first_party(OSU_ID)
            )
            .is_ok());
    }
}
