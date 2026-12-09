use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use clipline_plugin_protocol::KnownLogLocation;
use clipline_storage::is_link_or_reparse_point;

#[cfg(windows)]
pub(crate) fn discover(locations: &[KnownLogLocation], documents: Option<PathBuf>) -> Vec<PathBuf> {
    use clipline_plugin_protocol::LogLocationRoot;
    let steam = if locations
        .iter()
        .any(|location| location.root == LogLocationRoot::SteamLibrary)
    {
        crate::game_discovery::steam_install_roots()
            .unwrap_or_default()
            .into_iter()
            .flat_map(|root| {
                crate::game_discovery::steam_libraries_from_root(&root).unwrap_or_default()
            })
            .collect()
    } else {
        Vec::new()
    };
    let local: Vec<_> = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    let roaming: Vec<_> = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    let documents: Vec<_> = documents.into_iter().collect();
    discover_in(locations, |location| match location.root {
        LogLocationRoot::LocalAppdata => &local,
        LogLocationRoot::Appdata => &roaming,
        LogLocationRoot::Documents => &documents,
        LogLocationRoot::SteamLibrary => &steam,
    })
}

fn discover_in<'a>(
    locations: &[KnownLogLocation],
    roots: impl Fn(&KnownLogLocation) -> &'a [PathBuf],
) -> Vec<PathBuf> {
    let mut candidates = BTreeSet::new();
    for location in locations {
        for root in roots(location) {
            // The canonical manifest validates relative paths. Verify the
            // host root and candidate ancestors again on the actual filesystem.
            if !verified_path(root).is_ok_and(|metadata| metadata.is_dir()) {
                continue;
            }
            let directory = root.join(&location.rel);
            if let Ok(Some(file)) =
                newest_matching(&directory, std::slice::from_ref(&location.filename_glob))
            {
                candidates.insert(file);
            }
        }
    }
    candidates.into_iter().take(32).collect()
}

pub(crate) fn verified_path(path: &Path) -> io::Result<fs::Metadata> {
    if !path.is_absolute()
        || path.components().any(|part| match part {
            Component::ParentDir => true,
            Component::Normal(name) => {
                let name = name.to_string_lossy();
                name.contains(':') || name.ends_with(['.', ' '])
            }
            #[cfg(windows)]
            Component::Prefix(prefix) => matches!(
                prefix.kind(),
                std::path::Prefix::DeviceNS(_) | std::path::Prefix::Verbatim(_)
            ),
            _ => false,
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Choose an absolute log path",
        ));
    }
    let ancestors: Vec<_> = path.ancestors().skip(1).collect();
    for ancestor in ancestors.into_iter().rev() {
        if !ancestor.is_absolute() {
            continue;
        }
        let metadata = fs::symlink_metadata(ancestor)?;
        if !metadata.is_dir() || is_link_or_reparse_point(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Log path ancestors must be regular directories without links",
            ));
        }
    }
    let metadata = fs::symlink_metadata(path)?;
    if is_link_or_reparse_point(&metadata) || !(metadata.is_dir() || metadata.is_file()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Log paths must use regular files and directories without links",
        ));
    }
    Ok(metadata)
}

pub(super) fn newest_matching(directory: &Path, globs: &[String]) -> io::Result<Option<PathBuf>> {
    if !verified_path(directory)?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The log folder is unavailable",
        ));
    }
    let mut best = None;
    for entry in fs::read_dir(directory)?.filter_map(Result::ok) {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let matched = if globs.is_empty() {
            name.rsplit_once('.').is_some_and(|(_, ext)| {
                ext.eq_ignore_ascii_case("log") || ext.eq_ignore_ascii_case("txt")
            })
        } else {
            globs.iter().any(|glob| glob_matches(glob, name))
        };
        if !matched {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_or_reparse_point(&metadata) || !metadata.is_file() {
            continue;
        }
        let key = (metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH), path);
        if best.as_ref().is_none_or(|current| key > *current) {
            best = Some(key);
        }
    }
    if let Some((_, path)) = best {
        verified_path(&path)?;
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

fn glob_matches(glob: &str, file: &str) -> bool {
    let (pattern, file) = (glob.as_bytes(), file.as_bytes());
    let (mut p, mut f) = (0, 0);
    let mut star = None;
    while f < file.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p + 1, f));
                p += 1;
            }
            Some(ch) if *ch == b'?' || ch.eq_ignore_ascii_case(&file[f]) => {
                p += 1;
                f += 1;
            }
            _ => match star {
                Some((next, used)) => {
                    p = next;
                    f = used + 1;
                    star = Some((next, f));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|ch| *ch == b'*')
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_plugin_protocol::LogLocationRoot;
    use clipline_test_utils::TestDir;

    #[test]
    fn discovery_selects_matching_regular_files_under_the_supplied_root() {
        let root = TestDir::new("clipline-log-source", "discovery");
        let logs = root.path().join("Game/Logs");
        fs::create_dir_all(&logs).unwrap();
        let candidate = logs.join("WoWCombatLog-01.TXT");
        fs::write(&candidate, "").unwrap();
        fs::write(logs.join("secret.txt"), "").unwrap();
        fs::create_dir(logs.join("WoWCombatLog-02.txt")).unwrap();
        let location = KnownLogLocation {
            root: LogLocationRoot::Documents,
            rel: "Game/Logs".into(),
            filename_glob: "WoWCombatLog-??.txt".into(),
        };
        let roots = [root.path().to_owned()];
        assert_eq!(discover_in(&[location], |_| &roots), vec![candidate]);
    }

    #[cfg(unix)]
    #[test]
    fn discovery_rejects_links_at_directory_and_file_segments() {
        use std::os::unix::fs::symlink;
        let root = TestDir::new("clipline-log-source", "links");
        let logs = root.path().join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(root.path().join("secret"), "").unwrap();
        symlink(root.path().join("secret"), logs.join("fake.log")).unwrap();
        symlink(&logs, root.path().join("link")).unwrap();
        assert!(newest_matching(&root.path().join("link"), &[]).is_err());
        assert!(newest_matching(&logs, &[]).unwrap().is_none());
    }
}
