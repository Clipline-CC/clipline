use clipline_lol::bindings::{
    config_dir, validate_overrides, Bindings, Overrides, Profile, Profiles,
};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[test]
fn missing_cast_events_use_independent_shortcuts() {
    let keys = Bindings::resolve(&Profile::default(), "", &Overrides::new());
    assert_eq!(keys.labels("q"), "Q, Shift+Q, Alt+Q");
    assert_eq!(keys.labels("d"), "D, Shift+D, Alt+D");
    assert_eq!(keys.labels("item4"), "5, Shift+5, Alt+5");
    assert!(keys.labels("vision").contains("Shift+4"));
}

#[test]
fn clearing_quick_cast_disables_only_that_shortcut() {
    let profile = Profile::ini("[GameEvents]\nevtSmartCastSpell1=[<Unbound>]").unwrap();
    let keys = Bindings::resolve(&profile, "", &Overrides::new());
    assert_eq!(keys.labels("q"), "Q, Alt+Q");
}

#[test]
fn partial_config_keeps_defaults_and_respects_explicit_unbinds() {
    let profile = Profile::ini("[GameEvents]\nevtCastSpell1=[<Unbound>]\nevtCastSpell2=\nevtCastSpell3=[unknown]\nevtUseItem4=[t]").unwrap();
    let keys = Bindings::resolve(&profile, "Riven", &Overrides::new());
    assert_eq!(keys.labels("q"), "Shift+Q, Alt+Q");
    assert_eq!(keys.labels("w"), "Shift+W, Alt+W");
    assert_eq!(keys.labels("e"), "Shift+E, Alt+E");
    assert_eq!(keys.labels("r"), "R, Shift+R, Alt+R");
    assert_eq!(keys.labels("item4"), "T, Shift+5, Alt+5");
    assert_eq!(keys.labels("vision"), "4, Shift+4, Alt+4");
}

#[test]
fn parses_riot_nested_json_alternates_and_exact_modifiers() {
    let profile = Profile::persisted(
        r#"{"files":[{"name":"Input.ini","sections":[
        {"name":"GameEvents","settings":[{"name":"evtCastAvatarSpell1","value":"[Button 4],[d]"},
        {"name":"evtSmartCastAvatarSpell1","value":"[Shift][d]"},
        {"name":"evtSelfCastAvatarSpell1","value":"[Alt][d],"},
        {"name":"evtLevelSpell1","value":"[Ctrl][q]"}]},
        {"name":"Quickbinds","settings":[{"name":"evtCastSpell1smart","value":"1"}]}
    ]}]}"#,
    )
    .unwrap();
    let keys = Bindings::resolve(&profile, "Riven", &Overrides::new());
    assert_eq!(keys.labels("d"), "M4, D, Shift+D, Alt+D");
    assert_eq!(keys.labels("q"), "Q, Shift+Q, Alt+Q");
}

#[test]
fn champion_sections_override_only_affected_events_for_that_champion() {
    let profile = Profile::ini("[GameEvents]\nevtCastSpell3=[e]\n[GameEvents.Thresh]\nevtCastSpell3=[<Unbound>]\nevtSmartCastWithIndicatorSpell3=[Button 5]").unwrap();
    assert_eq!(
        Bindings::resolve(&profile, "Thresh", &Overrides::new()).labels("e"),
        "M5, Shift+E, Alt+E"
    );
    assert_eq!(
        Bindings::resolve(&profile, "Riven", &Overrides::new()).labels("e"),
        "E, Shift+E, Alt+E"
    );
}

#[test]
fn manual_replacements_take_precedence_and_displace_conflicting_defaults() {
    let manual = Overrides::from([
        ("q".into(), "F, Ctrl+M4".into()),
        ("e".into(), "Off".into()),
    ]);
    validate_overrides(&manual).unwrap();
    let keys = Bindings::resolve(&Profile::default(), "", &manual);
    assert_eq!(keys.labels("q"), "F, Ctrl+M4");
    assert_eq!(keys.labels("f"), "Shift+F, Alt+F");
    assert_eq!(keys.labels("e"), "");
}

#[test]
fn rejects_ambiguous_overrides_and_non_gameplay_controls() {
    for value in ["Ctrl", "Enter", "a,a", "F, G, H", "Q,", "Button 9", ""] {
        assert!(
            validate_overrides(&Overrides::from([("q".into(), value.into())])).is_err(),
            "{value}"
        );
    }
    assert!(validate_overrides(&Overrides::from([
        ("q".into(), "T".into()),
        ("w".into(), "t".into())
    ]))
    .is_err());
    assert!(validate_overrides(&Overrides::from([("attack".into(), "A".into())])).is_err());
}

const INI: &str = "input.ini";
const JSON: &str = "PersistedSettings.json";
const BASE: &str = "[GameEvents]\nevtCastSpell1=[t]";
const SAVED: &str = r#"{"Files":[{"Name":"INPUT.INI","Sections":[
    {"Name":"gameevents","Settings":[{"Name":"evtCastSpell1","Value":"[x]"}]},
    {"Name":"GameEvents.KaiSa","Settings":[{"Name":"evtCastSpell1","Value":"[v]"}]}
]}]}"#;

struct Config(PathBuf);

impl Config {
    fn new() -> Self {
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "combo-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, contents: &str, seconds: u64) {
        let path = self.0.join(name);
        fs::write(&path, contents).unwrap();
        let modified = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds);
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
    }

    fn profiles(&self) -> Profiles {
        Profiles::new(Some(self.0.clone()))
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn q(profile: &Profile, champion: &str) -> String {
    Bindings::resolve(profile, champion, &Overrides::new()).labels("q")
}

#[test]
fn only_input_gameplay_sections_supply_bindings() {
    let profile = Profile::persisted(r#"{"FILES":[
        {"NAME":"other.ini","SECTIONS":[{"NAME":"GameEvents","SETTINGS":[{"NAME":"evtCastSpell1","VALUE":"[x]"}]}]},
        {"NAME":"Input.ini","SECTIONS":[
            {"NAME":"Quickbinds","SETTINGS":[{"NAME":"evtCastSpell1","VALUE":"[t]"}]},
            {"NAME":"GameEvents.Other.More","SETTINGS":[{"NAME":"evtCastSpell1","VALUE":"[a]"}]},
            {"NAME":"GAMEEVENTS","SETTINGS":[{"NAME":"EVTCASTSPELL2","VALUE":""}]}
        ]}
    ]}"#).unwrap();
    let keys = Bindings::resolve(&profile, "OtherMore", &Overrides::new());
    assert_eq!(keys.labels("q"), "Q, Shift+Q, Alt+Q");
    assert_eq!(keys.labels("w"), "Shift+W, Alt+W");
}

#[test]
fn champion_shortcut_displaces_an_explicit_global_conflict() {
    let profile = Profile::ini(
        "\u{feff}[GameEvents]\nevtCastSpell1=[t]\n[gameevents.KaiSa]\nEVTCASTSPELL2=[T]",
    )
    .unwrap();
    let keys = Bindings::resolve(&profile, "Kai'Sa", &Overrides::new());
    assert_eq!(keys.labels("q"), "Shift+Q, Alt+Q");
    assert_eq!(keys.labels("w"), "T, Shift+W, Alt+W");
    assert_eq!(q(&profile, "Riven"), "T, Shift+Q, Alt+Q");
}

#[test]
fn manual_shortcut_displaces_a_champion_binding() {
    let profile = Profile::persisted(SAVED).unwrap();
    let keys = Bindings::resolve(
        &profile,
        "Kai'Sa",
        &Overrides::from([("w".into(), "V".into())]),
    );
    assert_eq!(keys.labels("q"), "Shift+Q, Alt+Q");
    assert_eq!(keys.labels("w"), "V");
}

#[test]
fn missing_configuration_uses_defaults() {
    let mut profiles = Profiles::new(None);
    assert_eq!(profiles.source(), "Defaults");
    assert_eq!(q(profiles.profile(), "Riven"), "Q, Shift+Q, Alt+Q");
    assert!(!profiles.refresh());
}

#[test]
fn newer_ini_replaces_the_whole_snapshot_including_champions() {
    let dir = Config::new();
    dir.write(INI, BASE, 0);
    dir.write(JSON, SAVED, 10);
    let mut profiles = dir.profiles();
    assert_eq!(profiles.source(), JSON);
    assert_eq!(q(profiles.profile(), "Kai'Sa"), "V, Shift+Q, Alt+Q");
    dir.write(INI, BASE, 20);
    assert!(profiles.refresh());
    assert_eq!(profiles.source(), INI);
    assert_eq!(q(profiles.profile(), "Kai'Sa"), "T, Shift+Q, Alt+Q");
    assert!(!profiles.refresh());
}

#[test]
fn malformed_newer_json_does_not_hide_valid_ini_at_startup() {
    let dir = Config::new();
    dir.write(INI, BASE, 0);
    dir.write(JSON, "{\"files\":[", 10);
    assert_eq!(dir.profiles().source(), INI);
}

#[test]
fn interrupted_save_does_not_roll_back_to_a_stale_champion() {
    let dir = Config::new();
    dir.write(JSON, SAVED, 0);
    dir.write(INI, BASE, 10);
    let mut profiles = dir.profiles();
    dir.write(INI, "[GameEvents]\nevtCastSpell1=[a]\nevtCastSpell2=[", 20);
    assert!(!profiles.refresh());
    assert_eq!(q(profiles.profile(), "Kai'Sa"), "T, Shift+Q, Alt+Q");
    dir.write(INI, "[GameEvents]\nevtCastSpell1=[b]", 20);
    assert!(profiles.refresh());
    assert_eq!(q(profiles.profile(), "Kai'Sa"), "B, Shift+Q, Alt+Q");
}

#[test]
fn unchanged_bindings_can_change_source_without_triggering_a_reload() {
    let dir = Config::new();
    dir.write(INI, BASE, 0);
    let mut profiles = dir.profiles();
    dir.write(
        JSON,
        r#"{"files":[{"name":"Input.ini","sections":[{"name":"GameEvents","settings":[
        {"name":"evtCastSpell1","value":"[T]"},{"name":"evtLevelSpell1","value":"[v]"}
    ]}]}]}"#,
        10,
    );
    assert!(!profiles.refresh());
    assert_eq!(profiles.source(), JSON);
}

#[test]
fn executable_selects_its_sibling_config_directory() {
    let install = Path::new("Riot Games").join("League of Legends");
    let exe = install.join("gAme").join("League of Legends.EXE");
    assert_eq!(config_dir(Some(&exe)), Some(install.join("Config")));
}

#[test]
fn torn_json_does_not_reactivate_an_ini_with_the_same_timestamp() {
    let dir = Config::new();
    dir.write(INI, BASE, 0);
    dir.write(JSON, SAVED, 0);
    let mut profiles = dir.profiles();
    assert_eq!(profiles.source(), JSON);
    dir.write(JSON, "{\"files\":", 0);
    assert!(!profiles.refresh());
    assert_eq!(profiles.source(), JSON);
    assert_eq!(q(profiles.profile(), "Kai'Sa"), "V, Shift+Q, Alt+Q");
}

#[test]
fn same_timestamp_rewrite_can_remove_just_the_champion_override() {
    let dir = Config::new();
    dir.write(
        INI,
        &format!("{BASE}\n[GameEvents.Riven]\nevtCastSpell1=[f]"),
        0,
    );
    let mut profiles = dir.profiles();
    assert_eq!(q(profiles.profile(), "Riven"), "F, Shift+Q, Alt+Q");
    dir.write(INI, BASE, 0);
    assert!(profiles.refresh());
    assert_eq!(q(profiles.profile(), "Riven"), "T, Shift+Q, Alt+Q");
}

#[test]
fn oversized_ini_cannot_replace_the_last_good_save() {
    let dir = Config::new();
    dir.write(JSON, SAVED, 0);
    let mut profiles = dir.profiles();
    let oversized = format!("{BASE}\n;{}", "a".repeat(1024 * 1024));
    dir.write(INI, &oversized, 10);
    assert!(Profile::ini(&oversized).is_none());
    assert!(!profiles.refresh());
    assert_eq!(profiles.source(), JSON);
}

#[test]
fn unrecognized_sections_and_actions_do_not_make_a_save_valid() {
    assert!(
        Profile::ini("[GameEvents]\nevtLevelSpell1=[t]\n[Quickbinds]\nevtCastSpell1=[x]").is_none()
    );
    assert!(Profile::ini("[GameEvents.]\nevtCastSpell1=[x]").is_none());
    assert!(Profile::persisted(r#"{"files":[]}"#).is_none());
}

#[test]
fn a_conflict_hidden_by_an_automatic_binding_can_change_manual_resolution() {
    let dir = Config::new();
    dir.write(INI, &format!("{BASE}\nevtCastSpell2=[t]"), 0);
    let mut profiles = dir.profiles();
    let manual = Overrides::from([("q".into(), "off".into())]);
    assert_eq!(
        Bindings::resolve(profiles.profile(), "", &manual).labels("w"),
        "T, Shift+W, Alt+W"
    );
    dir.write(INI, &format!("{BASE}\nevtCastSpell2="), 10);
    assert!(profiles.refresh());
    assert_eq!(
        Bindings::resolve(profiles.profile(), "", &manual).labels("w"),
        "Shift+W, Alt+W"
    );
}

#[test]
fn get_preserves_explicit_champion_unbinds_and_falls_back_per_event() {
    let profile = Profile::ini(
        "[GameEvents]\nevtCastSpell1=[t]\nevtCastSpell2=[x]\n[GameEvents.KaiSa]\nevtCastSpell1=",
    )
    .unwrap();
    assert_eq!(profile.get("Kai'Sa", "EVTCASTSPELL1"), Some(""));
    assert_eq!(profile.get("kaisa", "evtCastSpell2"), Some("[x]"));
    assert_eq!(profile.get("", "evtCastSpell1"), Some("[t]"));
    assert_eq!(profile.get("Riven", "evtCastSpell3"), None);
}

#[test]
fn configured_keys_displace_defaults_without_stealing_modified_shortcuts() {
    let profile =
        Profile::ini("[GameEvents]\nevtUseItem1=[q]\nevtSmartCastSpell1=[Shift][q]").unwrap();
    let keys = Bindings::resolve(&profile, "", &Overrides::new());
    assert_eq!(keys.labels("q"), "Shift+Q, Alt+Q");
    assert_eq!(keys.labels("item1"), "Q, Shift+1, Alt+1");
}
