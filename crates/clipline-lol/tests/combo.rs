use clipline_lol::bindings::{
    config_dir, validate_overrides, Bindings, Overrides, Profile, Profiles,
};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

struct Config(PathBuf);
impl Config {
    fn new(name: &str) -> Self {
        let p = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("combo-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn write(&self, name: &str, body: &str, secs: u64) {
        let p = self.0.join(name);
        fs::write(&p, body).unwrap();
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        File::options().write(true).open(p).unwrap().set_modified(t).unwrap();
    }
}
impl Drop for Config {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

const BASE: &str = "[GameEvents]\nevtCastSpell1=[t]";
const SAVED: &str = r#"{"Files":[{"Name":"INPUT.INI","Sections":[
    {"Name":"gameevents","Settings":[{"Name":"evtCastSpell1","Value":"[x]"},
      {"Name":"evtCastAvatarSpell1","Value":"[Button 4],[d]"},
      {"Name":"evtLevelSpell1","Value":"[Ctrl][q]"}]},
    {"Name":"GameEvents.KaiSa","Settings":[{"Name":"evtCastSpell1","Value":"[v]"}]}
]}]}"#;

#[test]
fn resolves_defaults_unbinds_alternates_champions_and_overrides() {
    let def = Bindings::resolve(&Profile::default(), "", &Overrides::new());
    assert_eq!(def.labels("q"), "Q, Shift+Q, Alt+Q");
    assert_eq!(def.labels("vision"), "4, Shift+4, Alt+4");

    let ini = Profile::ini(
        "\u{feff}[GameEvents]\nevtCastSpell1=[<Unbound>]\nevtSmartCastSpell1=[<Unbound>]\n\
         evtUseItem4=[t]\n[GameEvents.KaiSa]\nevtCastSpell2=[Alt][q]\nevtCastSpell1=",
    )
    .unwrap();
    let k = Bindings::resolve(&ini, "Kai'Sa", &Overrides::new());
    assert_eq!(k.labels("q"), "");
    assert_eq!(k.labels("w"), "Alt+Q, Shift+W, Alt+W");
    assert_eq!(k.labels("item4"), "T, Shift+5, Alt+5");
    assert_eq!(ini.get("Kai'Sa", "evtCastSpell1"), Some(""));

    let persisted = Profile::persisted(SAVED).unwrap();
    let pk = Bindings::resolve(&persisted, "Kai'Sa", &Overrides::new());
    assert_eq!(pk.labels("q"), "V, Shift+Q, Alt+Q");
    assert_eq!(pk.labels("d"), "M4, D, Shift+D, Alt+D");

    let manual = Overrides::from([("q".into(), "F, Ctrl+M4".into()), ("e".into(), "Off".into())]);
    validate_overrides(&manual).unwrap();
    let mk = Bindings::resolve(&persisted, "Kai'Sa", &manual);
    assert_eq!(mk.labels("q"), "F, Ctrl+M4");
    assert_eq!(mk.labels("f"), "Shift+F, Alt+F");
    assert_eq!(mk.labels("e"), "");

    for bad in ["Ctrl", "Enter", "a,a", "F, G, H", "Q,", "Button 9", ""] {
        assert!(validate_overrides(&Overrides::from([("q".into(), bad.into())])).is_err());
    }
    assert!(validate_overrides(&Overrides::from([("q".into(), "T".into()), ("w".into(), "t".into())])).is_err());
    assert!(validate_overrides(&Overrides::from([("attack".into(), "A".into())])).is_err());
    assert!(Profile::ini("[GameEvents]\nevtLevelSpell1=[t]").is_none());
    assert!(Profile::ini("[GameEvents.]\nevtCastSpell1=[x]").is_none());
}

#[test]
fn profiles_handle_reload_ties_torn_saves_and_config_dir() {
    let dir = Config::new("profiles");
    dir.write("input.ini", BASE, 0);
    dir.write("PersistedSettings.json", SAVED, 0);
    let mut p = Profiles::new(Some(dir.0.clone()));
    assert_eq!(p.source(), "PersistedSettings.json");
    assert_eq!(Bindings::resolve(p.profile(), "Kai'Sa", &Overrides::new()).labels("q"), "V, Shift+Q, Alt+Q");

    // Torn JSON does not fall back to same-timestamp INI.
    dir.write("PersistedSettings.json", "{\"files\":", 0);
    assert!(!p.refresh());
    assert_eq!(p.source(), "PersistedSettings.json");

    // Newer valid INI replaces whole snapshot including champions; torn INI keeps last good.
    dir.write("input.ini", BASE, 10);
    assert!(p.refresh());
    assert_eq!(p.source(), "input.ini");
    assert_eq!(Bindings::resolve(p.profile(), "Kai'Sa", &Overrides::new()).labels("q"), "T, Shift+Q, Alt+Q");
    dir.write("input.ini", "[GameEvents]\nevtCastSpell1=[", 20);
    assert!(!p.refresh());

    let install = Path::new("Riot Games").join("League of Legends");
    assert_eq!(config_dir(Some(&install.join("Game").join("League of Legends.EXE"))), Some(install.join("Config")));
    assert_eq!(Profiles::new(None).source(), "Defaults");
}

#[test]
fn deleted_profile_releases_older_alternate_but_torn_writes_do_not() {
    let dir = Config::new("deleted");
    dir.write("input.ini", BASE, 0);
    dir.write("PersistedSettings.json", SAVED, 10);
    let mut p = Profiles::new(Some(dir.0.clone()));
    dir.write("PersistedSettings.json", "{", 11);
    assert!(!p.refresh());
    assert_eq!(p.source(), "PersistedSettings.json");
    fs::remove_file(dir.0.join("PersistedSettings.json")).unwrap();
    assert!(p.refresh());
    assert_eq!(p.source(), "input.ini");
    assert_eq!(p.profile().get("", "evtCastSpell1"), Some("[t]"));
    fs::remove_file(dir.0.join("input.ini")).unwrap();
    assert!(p.refresh());
    assert_eq!(p.source(), "Defaults");
    assert!(!p.refresh());
}

#[test]
fn persistently_unreadable_profile_falls_back_then_recovers() {
    let dir = Config::new("unreadable");
    dir.write("input.ini", BASE, 10);
    dir.write("PersistedSettings.json", SAVED, 0);
    let mut p = Profiles::new(Some(dir.0.clone()));
    dir.write("input.ini", "[GameEvents]\nevtCastSpell1=[", 20);
    assert!(!p.refresh());
    assert_eq!(p.source(), "input.ini");
    assert!(p.refresh());
    assert_eq!(p.source(), "PersistedSettings.json");
    dir.write("input.ini", BASE, 21);
    assert!(p.refresh());
    assert_eq!(p.source(), "input.ini");
}
