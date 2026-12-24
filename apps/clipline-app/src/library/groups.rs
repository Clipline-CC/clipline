use super::*;
use std::io::Write;

pub(crate) const MAX_GROUP_NAME_CHARS: usize = 80;

pub(crate) const MAX_COMPILATION_CLIPS: usize = 64;

pub(crate) const GROUP_ORDER_JOURNAL_FILE: &str = ".clipline-group-order.json";

pub(crate) const GROUP_ORDER_COMMITTED_FILE: &str = ".clipline-group-order.committed";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GroupMember {
    pub(crate) path: PathBuf,
    pub(crate) group: ClipGroup,
    pub(crate) modified_unix: u64,
}

#[derive(serde::Serialize)]
pub struct GroupOrderUpdate {
    pub path: String,
    pub order: u32,
}

#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GroupOrderJournal {
    pub(crate) entries: Vec<GroupOrderJournalEntry>,
}

#[derive(Clone, Debug, PartialEq)]
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct GroupOrderJournalEntry {
    pub(crate) relative_path: PathBuf,
    pub(crate) previous: ClipMetadata,
}

pub(crate) fn group_for_export(root: &Path, requested: &str) -> Result<ClipGroup, String> {
    let name = normalized_group_name(requested)?;
    let (members, _) = scan_group(root, &name)?;
    let mut members = members;
    members.sort_by_key(|member| std::cmp::Reverse(member.modified_unix));
    let existing: Vec<ClipGroup> = members.into_iter().map(|member| member.group).collect();
    let (name, order) = canonical_group(&existing, &name);
    Ok(ClipGroup { name, order })
}

pub(crate) fn normalized_group_name(input: &str) -> Result<String, String> {
    let name = input.trim();
    if name.is_empty() {
        return Err("group name is required".into());
    }
    if name.chars().any(char::is_control) {
        return Err("group name contains a control character".into());
    }
    if name.chars().count() > MAX_GROUP_NAME_CHARS {
        return Err(format!(
            "group name cannot exceed {MAX_GROUP_NAME_CHARS} characters"
        ));
    }
    Ok(name.to_string())
}

pub(crate) fn group_name_key(name: &str) -> String {
    name.to_lowercase()
}

pub(crate) fn canonical_group(existing: &[ClipGroup], requested: &str) -> (String, u32) {
    let requested_key = group_name_key(requested);
    let matching: Vec<&ClipGroup> = existing
        .iter()
        .filter(|group| group_name_key(&group.name) == requested_key)
        .collect();
    let name = matching
        .first()
        .map(|group| group.name.clone())
        .unwrap_or_else(|| requested.to_string());
    let order = matching
        .into_iter()
        .map(|group| group.order)
        .max()
        .and_then(|order| order.checked_add(1))
        .unwrap_or(0);
    (name, order)
}

#[cfg(test)]
pub(crate) fn group_members(root: &Path, name: &str) -> Result<Vec<GroupMember>, String> {
    recover_group_order_transaction(root)?;
    group_members_unrecovered(root, name)
}

pub(crate) fn group_members_unrecovered(root: &Path, name: &str) -> Result<Vec<GroupMember>, String> {
    let (members, _) = scan_group(root, name)?;
    Ok(members)
}

fn scan_group(root: &Path, name: &str) -> Result<(Vec<GroupMember>, Vec<PathBuf>), String> {
    let key = group_name_key(name);
    let (mut members, mut compilations) =
        scan_group_metadata(root, |name| group_name_key(name) == key)?;
    sort_group_members(&mut members);
    let mut compilations = compilations.remove(&key).unwrap_or_default();
    compilations.sort();
    Ok((members, compilations))
}

type CompilationPathsByGroup = HashMap<String, Vec<PathBuf>>;

fn scan_group_metadata(
    root: &Path,
    include_group: impl Fn(&str) -> bool,
) -> Result<(Vec<GroupMember>, CompilationPathsByGroup), String> {
    let mut members = Vec::new();
    let mut compilations: CompilationPathsByGroup = HashMap::new();
    let mut read = |entry: std::fs::DirEntry| {
        let sidecar = entry.path();
        let Some(stem) = sidecar
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(clipline_storage::CLIP_OWNERSHIP_MARKER_SUFFIX))
        else {
            return;
        };
        let path = sidecar.with_file_name(format!("{stem}.mp4"));
        let Some(metadata) = read_clip_metadata(&path) else {
            return;
        };
        let is_compilation = clip_kind_from_metadata(&path, &metadata) == "compilation";
        let compilation_group = metadata
            .source_group
            .filter(|name| is_compilation && include_group(name));
        let group = metadata.group.filter(|group| include_group(&group.name));
        if compilation_group.is_none() && group.is_none() {
            return;
        }
        let Ok(file) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if !file.is_file() || clipline_storage::is_link_or_reparse_point(&file) {
            return;
        }
        if let Some(name) = compilation_group {
            compilations
                .entry(group_name_key(&name))
                .or_default()
                .push(path.clone());
        }
        if let Some(group) = group {
            let modified_unix = file
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |duration| duration.as_secs());
            members.push(GroupMember {
                path,
                group,
                modified_unix,
            });
        }
    };
    for entry in std::fs::read_dir(root)
        .map_err(|error| error.to_string())?
        .flatten()
    {
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && std::fs::symlink_metadata(entry.path())
                .is_ok_and(|meta| !clipline_storage::is_link_or_reparse_point(&meta))
        {
            match std::fs::read_dir(entry.path()) {
                Ok(entries) => entries.flatten().for_each(&mut read),
                Err(error) => {
                    tracing::warn!(event = "group_scan_partial", path = ?entry.path(), %error)
                }
            }
        } else {
            read(entry);
        }
    }
    Ok((members, compilations))
}

pub(crate) fn sort_group_members(members: &mut [GroupMember]) {
    members.sort_by(|left, right| {
        left.group
            .order
            .cmp(&right.group.order)
            .then(left.modified_unix.cmp(&right.modified_unix))
            .then_with(|| left.path.cmp(&right.path))
    });
}

pub(crate) fn windows_clip_path_key(path: &Path) -> String {
    let text = path.display().to_string().replace('/', r"\");
    let lower = text.to_lowercase();
    let normalized = if let Some(path) = lower.strip_prefix(r"\\?\unc\") {
        format!(r"\\{path}")
    } else if let Some(path) = lower.strip_prefix(r"\\?\") {
        path.to_string()
    } else {
        lower
    };
    format!("windows:{normalized}")
}

#[cfg(test)]
pub(crate) fn group_fingerprint(members: &[GroupMember]) -> String {
    members
        .iter()
        .map(|member| windows_clip_path_key(&member.path))
        .collect::<Vec<_>>()
        .join("\0")
}

pub(crate) fn reordered_members(
    mut members: Vec<GroupMember>,
    ordered_paths: &[PathBuf],
) -> Result<Vec<GroupMember>, String> {
    if ordered_paths.len() != members.len() {
        return Err("group reorder must include every member exactly once".into());
    }
    let mut by_path = HashMap::with_capacity(members.len());
    for member in members.drain(..) {
        if by_path
            .insert(windows_clip_path_key(&member.path), member)
            .is_some()
        {
            return Err("group contains duplicate clip paths".into());
        }
    }
    let mut seen = HashSet::with_capacity(ordered_paths.len());
    let mut reordered = Vec::with_capacity(ordered_paths.len());
    for path in ordered_paths {
        let key = windows_clip_path_key(path);
        if !seen.insert(key.clone()) {
            return Err("group reorder contains a duplicate clip".into());
        }
        let member = by_path
            .remove(&key)
            .ok_or_else(|| "group reorder contains a clip outside this group".to_string())?;
        reordered.push(member);
    }
    if !by_path.is_empty() {
        return Err("group reorder omitted a member".into());
    }
    for (order, member) in reordered.iter_mut().enumerate() {
        member.group.order = order as u32;
    }
    Ok(reordered)
}

pub(crate) fn group_order_journal_path(root: &Path) -> PathBuf {
    root.join(GROUP_ORDER_JOURNAL_FILE)
}

pub(crate) fn group_order_committed_path(root: &Path) -> PathBuf {
    root.join(GROUP_ORDER_COMMITTED_FILE)
}

fn canonical_group_clip(
    root: &Path,
    canonical_root: &Path,
    path: &Path,
) -> Result<PathBuf, String> {
    crate::settings::persistence::require_local_path(path)?;
    if !crate::settings::validation::same_or_nested_path(path, root)
        || path.components().any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("group clip escaped its media root".into());
    }
    let canonical_path = path
        .canonicalize()
        .map_err(|error| format!("resolve group clip {path:?}: {error}"))?;
    let relative = canonical_path
        .strip_prefix(canonical_root)
        .map_err(|_| format!("group clip {canonical_path:?} escaped root {canonical_root:?}"))?
        .to_path_buf();
    validate_group_relative_clip(&relative)?;
    Ok(relative)
}

fn validate_group_relative_clip(relative: &Path) -> Result<(), String> {
    if !(1..=2).contains(&relative.components().count())
        || relative
            .components()
            .any(|part| !matches!(part, std::path::Component::Normal(_)))
        || relative.extension().and_then(|value| value.to_str()) != Some("mp4")
    {
        return Err(format!("invalid group journal clip path {relative:?}"));
    }
    Ok(())
}

pub(crate) fn write_group_order_journal(
    root: &Path,
    entries: &[(PathBuf, ClipMetadata)],
) -> Result<(), String> {
    let target = group_order_journal_path(root);
    if target.exists() {
        return Err("a group reorder recovery is already pending".into());
    }
    let canonical_root = canonical_media_root(root)?;
    let entries = entries
        .iter()
        .map(|(path, previous)| {
            let relative_path = canonical_group_clip(root, &canonical_root, path)?;
            Ok(GroupOrderJournalEntry {
                relative_path,
                previous: previous.clone(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let bytes = util::serialize_json_sidecar(&GroupOrderJournal { entries })?;
    let tmp = crate::settings::persistence::sibling_tmp_path(&target)?;
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)
            .map_err(|error| format!("create group order journal: {error}"))?;
        file.write_all(&bytes)
            .map_err(|error| format!("write group order journal: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("sync group order journal: {error}"))?;
        drop(file);
        crate::windows::replace_file(&tmp, &target)
            .map_err(|error| format!("publish group order journal: {error}"))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    result
}

pub(crate) fn recover_group_order_transaction_unlocked(root: &Path) -> Result<(), String> {
    let committed_path = group_order_committed_path(root);
    if committed_path.is_file() {
        let _ = std::fs::remove_file(committed_path);
    } else if committed_path.exists() {
        return Err("group order commit marker is not a file".into());
    }
    let journal_path = group_order_journal_path(root);
    if !journal_path.exists() {
        return Ok(());
    }
    if !journal_path.is_file() {
        return Err("group order recovery path is not a file".into());
    }
    let journal = match util::read_json_sidecar::<GroupOrderJournal>(&journal_path) {
        Ok(journal) => journal,
        Err(error) if error.starts_with("parse sidecar ") || error.ends_with("exceeds size limit") => {
            let quarantine = loop {
                let candidate = crate::settings::persistence::sibling_tmp_path(
                    &root.join(".clipline-group-order-invalid.json"),
                )?;
                match std::fs::symlink_metadata(&candidate) {
                    Ok(_) => continue,
                    Err(cause) if cause.kind() == std::io::ErrorKind::NotFound => break candidate,
                    Err(cause) => return Err(format!("inspect quarantine destination: {cause}")),
                }
            };
            std::fs::rename(&journal_path, &quarantine)
                .map_err(|cause| format!("preserve invalid group order journal: {cause}"))?;
            tracing::warn!(event = "invalid_group_order_journal", error = %error, preserved = ?quarantine);
            return Ok(());
        }
        Err(error) => return Err(error),
    }
        .ok_or_else(|| "group order journal disappeared during recovery".to_string())?;
    let canonical_root = canonical_media_root(root)?;
    let mut entries = Vec::new();
    for entry in journal.entries {
        validate_group_relative_clip(&entry.relative_path)?;
        let candidate = canonical_root.join(entry.relative_path);
        let path = match candidate.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("resolve group clip {candidate:?}: {error}")),
        };
        let relative = path
            .strip_prefix(&canonical_root)
            .map_err(|_| format!("group clip {path:?} escaped root {canonical_root:?}"))?;
        validate_group_relative_clip(relative)?;
        entries.push((path, entry.previous));
    }
    for (path, previous) in entries {
        write_clip_metadata(&path, &previous)?;
    }
    std::fs::remove_file(&journal_path)
        .map_err(|error| format!("finish group order recovery: {error}"))
}

#[cfg(test)]
pub(crate) fn recover_group_order_transaction(root: &Path) -> Result<(), String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)
}

#[cfg(test)]
pub(crate) fn persist_group_order(root: &Path, members: &[GroupMember]) -> Result<(), String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)?;
    let Some(member) = members.first() else { return Ok(()) };
    let compilations = group_compilation_paths_unrecovered(root, &member.group.name)?;
    persist_group_order_unlocked(root, members, &compilations)
}

fn persist_group_order_unlocked(
    root: &Path,
    members: &[GroupMember],
    compilations: &[PathBuf],
) -> Result<(), String> {
    if members.is_empty() {
        return Ok(());
    }
    // Upload lease registration shares our mutation lock, so no new app lease
    // can appear after this complete preflight and before cleanup.
    preflight_group_compilations_unlocked(compilations)?;
    let mut updates = Vec::new();
    for member in members {
        let metadata_path = clip_metadata_path(&member.path);
        let previous: ClipMetadata = util::read_json_sidecar(&metadata_path)?
            .ok_or_else(|| "group member metadata disappeared".to_string())?;
        if previous.group.as_ref() == Some(&member.group) {
            continue;
        }
        let mut next = previous.clone();
        next.group = Some(member.group.clone());
        updates.push((member.path.clone(), previous, next));
    }
    if updates.is_empty() {
        cleanup_group_compilations_unlocked(root, compilations);
        return Ok(());
    }
    let previous = updates
        .iter()
        .map(|(path, previous, _)| (path.clone(), previous.clone()))
        .collect::<Vec<_>>();
    write_group_order_journal(root, &previous)?;

    let journal_path = group_order_journal_path(root);
    let committed_path = group_order_committed_path(root);
    let result = (|| {
        for (path, _, next) in &updates {
            write_clip_metadata(path, next)?;
        }
        crate::windows::replace_file(&journal_path, &committed_path)
            .map_err(|error| format!("finish group reorder: {error}"))
    })();
    if let Err(error) = result {
        return match recover_group_order_transaction_unlocked(root) {
            Ok(()) => Err(error),
            Err(rollback) => Err(format!("{error}; rollback group order: {rollback}")),
        };
    }
    cleanup_group_compilations_unlocked(root, compilations);
    let _ = std::fs::remove_file(committed_path);
    Ok(())
}

fn cleanup_group_compilations_unlocked(root: &Path, paths: &[PathBuf]) {
    // ponytail: fingerprints reject stale group output; retry failed cleanup on
    // the next group mutation rather than reject an already committed reorder.
    for path in paths {
        if let Err(error) = remove_clip_files_unlocked(path, root) {
            tracing::warn!(event = "group_compilation_cleanup_failed", compilation = ?path, error = %error);
        }
    }
}

fn preflight_group_compilations_unlocked(paths: &[PathBuf]) -> Result<(), String> {
    for path in paths {
        if let Some(error) = crate::cloud_upload::active_upload_source_error(path) {
            return Err(error);
        }
    }
    Ok(())
}

pub(super) fn group_compilation_paths_unrecovered(root: &Path, name: &str) -> Result<Vec<PathBuf>, String> {
    let (_, compilations) = scan_group(root, name)?;
    Ok(compilations)
}

pub(crate) fn remove_group_compilations_unlocked(root: &Path, name: &str) -> Result<(), String> {
    let paths = group_compilation_paths_unrecovered(root, name)?;
    remove_compilation_paths_unlocked(root, &paths)
}

pub(super) fn group_compilation_paths_by_name(
    root: &Path,
    group_keys: &HashSet<String>,
) -> Result<CompilationPathsByGroup, String> {
    let (_, paths) = scan_group_metadata(root, |name| group_keys.contains(&group_name_key(name)))?;
    Ok(paths)
}

pub(super) fn remove_compilation_paths_unlocked(
    root: &Path,
    paths: &[PathBuf],
) -> Result<(), String> {
    preflight_group_compilations_unlocked(paths)?;
    for path in paths {
        remove_clip_files_unlocked(path, root)
            .map_err(|error| format!("remove group compilation {path:?}: {error}"))?;
    }
    Ok(())
}

fn reorder_group_file(
    root: &Path,
    name: &str,
    ordered_paths: &[PathBuf],
) -> Result<Vec<GroupOrderUpdate>, String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)?;
    let (members, compilations) = scan_group(root, name)?;
    let members = reordered_members(members, ordered_paths)?;
    persist_group_order_unlocked(root, &members, &compilations)?;
    Ok(members
        .into_iter()
        .map(|member| GroupOrderUpdate {
            path: member.path.display().to_string(),
            order: member.group.order,
        })
        .collect())
}

pub(crate) fn remove_from_group_file(root: &Path, path: &Path) -> Result<(), String> {
    let _guard = crate::gc::lock_clip_mutations();
    recover_group_order_transaction_unlocked(root)?;
    let mut metadata = read_clip_metadata_checked(path)?.unwrap_or_default();
    let group = metadata.group.take().ok_or("clip is not in a group")?;
    let compilations = group_compilation_paths_unrecovered(root, &group.name)?;
    preflight_group_compilations_unlocked(&compilations)?;
    write_clip_metadata(path, &metadata)?;
    cleanup_group_compilations_unlocked(root, &compilations);
    Ok(())
}

/// Moves whole, ungrouped clips into a group (membership is sidecar metadata, so
/// no media is touched). Order, stale-compilation cleanup and crash rollback all
/// ride the same journaled transaction as a reorder.
fn add_to_group_file(
    root: &Path,
    name: &str,
    paths: &[PathBuf],
) -> Result<(), String> {
    let name = normalized_group_name(name)?;
    if paths.is_empty() {
        return Err("choose at least one clip to add".into());
    }
    let _guard = crate::gc::lock_clip_mutations();
    let canonical_root = canonical_media_root(root)?;
    let paths = paths
        .iter()
        .map(|path| {
            let path = path.to_str().ok_or("clip path must be UTF-8")?;
            validate_clip_path_from_canonical_root(root, &canonical_root, path)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let root = canonical_root.as_path();
    recover_group_order_transaction_unlocked(root)?;
    let (mut members, compilations) = scan_group(root, &name)?;
    let existing: Vec<ClipGroup> = members.iter().map(|member| member.group.clone()).collect();
    let (canonical, mut order) = canonical_group(&existing, &name);
    let mut seen = HashSet::new();
    for path in paths {
        if !seen.insert(windows_clip_path_key(&path)) {
            continue;
        }
        let metadata = read_clip_metadata_checked(&path)?
            .ok_or("this clip has no Clipline metadata and cannot join a group")?;
        if metadata.group.is_some() {
            return Err("clip is already in a group".into());
        }
        if clip_kind_from_metadata(&path, &metadata) == "compilation" {
            return Err("a group compilation cannot join a group".into());
        }
        members.push(GroupMember {
            path,
            group: ClipGroup {
                name: canonical.clone(),
                order,
            },
            modified_unix: 0,
        });
        order = order.checked_add(1).ok_or("group is full")?;
    }
    if members.len() > MAX_COMPILATION_CLIPS {
        return Err(format!(
            "a group can hold at most {MAX_COMPILATION_CLIPS} clips"
        ));
    }
    persist_group_order_unlocked(root, &members, &compilations)
}

#[crate::ipc::command]
pub async fn add_to_group(
    name: String,
    paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<(), String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let paths: Vec<_> = paths.into_iter().map(PathBuf::from).collect();
        add_to_group_file(&root, &name, &paths)
    })
    .await
    .map_err(|error| format!("add to group task: {error}"))?
}

#[crate::ipc::command]
pub async fn reorder_group(
    name: String,
    ordered_paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<Vec<GroupOrderUpdate>, String> {
    let name = normalized_group_name(&name)?;
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let canonical = canonical_media_root(&root)?;
        let ordered_paths = ordered_paths
            .iter()
            .map(|path| validate_clip_path_from_canonical_root(&root, &canonical, path))
            .collect::<Result<Vec<_>, _>>()?;
        reorder_group_file(&root, &name, &ordered_paths)
    })
    .await
    .map_err(|error| format!("reorder group task: {error}"))?
}

#[crate::ipc::command]
pub async fn remove_from_group(
    path: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<(), String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let target = validate_clip_path_in_root(&root, &path)?;
        remove_from_group_file(&root, &target)
    })
    .await
    .map_err(|error| format!("remove from group task: {error}"))?
}

#[crate::ipc::command]
pub async fn export_group(
    app: AppHandle,
    name: String,
    settings: crate::ipc::State<'_, StorageSettings>,
    exports: crate::ipc::State<'_, GroupCompilationState>,
) -> Result<ClipInfo, String> {
    let name = normalized_group_name(&name)?;
    let media_dir = settings.media_dir();
    let job = exports.begin();
    crate::ipc::async_runtime::spawn_blocking(move || {
        let root = clips_dir(&media_dir)?;
        let exported = export_group_file(&root, &name, &job)?;
        allow_local_clip_asset(&app, &root, Path::new(&exported.path))?;
        Ok(exported)
    })
    .await
    .map_err(|error| format!("export group task: {error}"))?
}

#[cfg(test)]
impl GroupMember {
    pub(crate) fn test(path: &str, order: u32) -> Self {
        Self {
            path: PathBuf::from(path),
            group: ClipGroup {
                name: "Highlights".into(),
                order,
            },
            modified_unix: 0,
        }
    }
}
#[cfg(test)]
fn member_paths(members: &[GroupMember]) -> Vec<&str> {
    members
        .iter()
        .map(|member| member.path.to_str().unwrap())
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
        #[test]
        fn group_names_are_trimmed_bounded_and_control_free() {
            assert_eq!(
                normalized_group_name("  Highlights  ").unwrap(),
                "Highlights"
            );
            assert!(normalized_group_name("   ").is_err());
            assert!(normalized_group_name("bad\nname").is_err());
            assert!(normalized_group_name(&"x".repeat(81)).is_err());
        }
        #[test]
        fn existing_group_spelling_wins_and_new_order_appends() {
            let groups = vec![
                ClipGroup {
                    name: "Highlights".into(),
                    order: 0,
                },
                ClipGroup {
                    name: "Highlights".into(),
                    order: 4,
                },
                ClipGroup {
                    name: "Other".into(),
                    order: 9,
                },
            ];

            assert_eq!(
                canonical_group(&groups, "highlights"),
                ("Highlights".into(), 5)
            );
            assert_eq!(canonical_group(&groups, "Fresh"), ("Fresh".into(), 0));
            assert_eq!(
                canonical_group(
                    &[ClipGroup {
                        name: "Éclair".into(),
                        order: 2,
                    }],
                    "éCLAIR",
                ),
                ("Éclair".into(), 3)
            );
        }
        #[test]
        fn reordering_matches_verbatim_windows_paths_and_rejects_bad_payloads() {
            let members = vec![
                GroupMember::test(r"D:\Clips\a.mp4", 0),
                GroupMember::test(r"D:\Clips\b.mp4", 1),
                GroupMember::test(r"D:\Clips\c.mp4", 2),
            ];

            let reordered = reordered_members(
                members.clone(),
                &[
                    PathBuf::from(r"\\?\D:\Clips\c.mp4"),
                    PathBuf::from(r"\\?\D:\Clips\a.mp4"),
                    PathBuf::from(r"\\?\D:\Clips\b.mp4"),
                ],
            )
            .unwrap();
            assert_eq!(
                member_paths(&reordered),
                [r"D:\Clips\c.mp4", r"D:\Clips\a.mp4", r"D:\Clips\b.mp4"]
            );
            assert_eq!(
                reordered
                    .iter()
                    .map(|member| member.group.order)
                    .collect::<Vec<_>>(),
                [0, 1, 2]
            );
            assert!(reordered_members(
                members.clone(),
                &[
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\c.mp4"),
                ],
            )
            .is_err());
            assert!(reordered_members(
                members,
                &[
                    PathBuf::from(r"D:\Clips\a.mp4"),
                    PathBuf::from(r"D:\Clips\b.mp4"),
                    PathBuf::from(r"D:\Clips\missing.mp4"),
                ],
            )
            .is_err());
        }
        #[test]
        fn group_fingerprint_is_path_spelling_independent_and_order_sensitive() {
            let plain = vec![
                GroupMember::test(r"D:\Clips\ÉCLAIR.mp4", 0),
                GroupMember::test(r"D:\Clips\b.mp4", 1),
            ];
            let verbatim = vec![
                GroupMember::test(r"\\?\d:\clips\éclair.mp4", 0),
                GroupMember::test(r"\\?\D:\Clips\B.mp4", 1),
            ];
            let reversed = vec![plain[1].clone(), plain[0].clone()];

            assert_eq!(
                group_fingerprint(&plain),
                "windows:d:\\clips\\éclair.mp4\0windows:d:\\clips\\b.mp4"
            );
            assert_eq!(group_fingerprint(&plain), group_fingerprint(&verbatim));
            assert_ne!(group_fingerprint(&plain), group_fingerprint(&reversed));
        }
        #[test]
        fn failed_group_order_write_rolls_back_earlier_sidecars() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "reorder-rollback");
            let a = dir.path().join("a.mp4");
            let b = dir.path().join("b.mp4");
            std::fs::write(&a, b"a").unwrap();
            std::fs::write(&b, b"b").unwrap();
            write_clip_metadata(
                &a,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 0,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            write_clip_metadata(
                &b,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 1,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            std::fs::create_dir(clip_metadata_path(&a).with_extension("clipline.json.tmp")).unwrap();
            let reordered = vec![
                GroupMember::test(b.to_str().unwrap(), 0),
                GroupMember::test(a.to_str().unwrap(), 1),
            ];

            assert!(persist_group_order(dir.path(), &reordered).is_err());
            assert_eq!(
                read_clip_metadata(&b)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(1)
            );
        }
        #[test]
        fn security_scan_journal_size_rejection_preserves_compilation_and_member_order() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "journal-size-reorder");
            let mut paths = Vec::new();
            let mut original = Vec::new();
            for order in 0..2 {
                let path = dir.path().join(format!("member-{order}.mp4"));
                std::fs::write(&path, b"clip").unwrap();
                write_clip_metadata(&path, &ClipMetadata {
                    group: Some(ClipGroup { name: "Highlights".into(), order }),
                    source_group_fingerprint: Some("a".repeat(4 * 1024 * 1024)),
                    ..ClipMetadata::default()
                }).unwrap();
                original.push(std::fs::read(clip_metadata_path(&path)).unwrap());
                paths.push(path);
            }
            let compilation = dir.path().join("compiled.mp4");
            std::fs::write(&compilation, b"compilation").unwrap();
            write_clip_metadata(&compilation, &ClipMetadata {
                kind: Some("compilation".into()), source_group: Some("Highlights".into()),
                ..ClipMetadata::default()
            }).unwrap();
            assert!(reorder_group_file(dir.path(), "Highlights", &[paths[1].clone(), paths[0].clone()])
                .err().unwrap().contains("size limit"));
            assert_eq!(std::fs::read(compilation).unwrap(), b"compilation");
            for (path, bytes) in paths.iter().zip(original) {
                assert!(path.exists());
                assert_eq!(std::fs::read(clip_metadata_path(path)).unwrap(), bytes);
            }
            assert!(!group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn security_scan_invalid_journal_does_not_block_library_or_change_metadata() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "invalid-journal");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let previous = ClipMetadata { title: Some("keep".into()), ..ClipMetadata::default() };
            write_clip_metadata(&clip, &previous).unwrap();
            let before = std::fs::read(clip_metadata_path(&clip)).unwrap();
            for bytes in [b"{".to_vec(), vec![b' '; util::MAX_JSON_SIDECAR_BYTES as usize + 1]] {
                std::fs::write(group_order_journal_path(dir.path()), &bytes).unwrap();
                assert!(list_clips_from_dir(dir.path().to_path_buf()).is_ok());
                assert!(!group_order_journal_path(dir.path()).exists());
                assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), before);
                assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|entry| {
                    entry.file_name().to_string_lossy().contains("group-order-invalid")
                        && std::fs::read(entry.path()).unwrap() == bytes
                }));
            }
        }

        #[test]
        fn security_scan_journal_paths_are_all_validated_before_rollback() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "journal-preflight");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let current = ClipMetadata { title: Some("current".into()), ..ClipMetadata::default() };
            write_clip_metadata(&clip, &current).unwrap();
            let before = std::fs::read(clip_metadata_path(&clip)).unwrap();
            let journal = GroupOrderJournal { entries: vec![
                GroupOrderJournalEntry { relative_path: "clip.mp4".into(), previous: ClipMetadata::default() },
                GroupOrderJournalEntry { relative_path: "../outside.mp4".into(), previous: ClipMetadata::default() },
            ] };
            std::fs::write(group_order_journal_path(dir.path()), serde_json::to_vec(&journal).unwrap()).unwrap();
            assert!(recover_group_order_transaction(dir.path()).is_err());
            assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), before);
            assert!(group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn library_recovers_group_order_when_a_journal_member_was_deleted() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "missing-journal-member");
            let a = dir.path().join("a.mp4");
            let b = dir.path().join("b.mp4");
            std::fs::write(&a, b"clip").unwrap();
            std::fs::write(&b, b"clip").unwrap();
            let previous = ClipMetadata {
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 0,
                }),
                ..ClipMetadata::default()
            };
            write_group_order_journal(
                dir.path(),
                &[(a.clone(), previous.clone()), (b.clone(), previous.clone())],
            )
            .unwrap();
            let mut changed = previous.clone();
            changed.group.as_mut().unwrap().order = 1;
            write_clip_metadata(&a, &changed).unwrap();
            std::fs::remove_file(b).unwrap();

            let scan = list_clips_from_dir(dir.path().to_path_buf()).unwrap();
            assert_eq!(scan.clips.len(), 1);
            assert_eq!(read_clip_metadata(&a), Some(previous));
            assert!(!group_order_journal_path(dir.path()).exists());
        }

        #[test]
        fn durable_journal_blocks_scans_until_rollback_can_finish() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "reorder-journal");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            let previous = ClipMetadata {
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 0,
                }),
                ..ClipMetadata::default()
            };
            write_clip_metadata(&clip, &previous).unwrap();
            write_group_order_journal(dir.path(), &[(clip.clone(), previous)]).unwrap();
            write_clip_metadata(
                &clip,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 1,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            let blocked_tmp = clip_metadata_path(&clip).with_extension("clipline.json.tmp");
            std::fs::create_dir(&blocked_tmp).unwrap();

            assert!(list_clips_from_dir(dir.path().to_path_buf()).is_err());
            assert!(group_order_journal_path(dir.path()).is_file());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(1)
            );

            std::fs::remove_dir(blocked_tmp).unwrap();
            recover_group_order_transaction(dir.path()).unwrap();
            assert!(!group_order_journal_path(dir.path()).exists());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(0)
            );

            write_clip_metadata(
                &clip,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order: 2,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
            std::fs::write(group_order_committed_path(dir.path()), b"").unwrap();
            recover_group_order_transaction(dir.path()).unwrap();
            assert!(!group_order_committed_path(dir.path()).exists());
            assert_eq!(
                read_clip_metadata(&clip)
                    .and_then(|metadata| metadata.group)
                    .map(|group| group.order),
                Some(2)
            );
        }
        #[test]
        fn reorder_refuses_to_overwrite_corrupt_member_metadata() {
            let dir = clipline_test_utils::TestDir::new("clipline-groups", "reorder-corrupt");
            let clip = dir.path().join("clip.mp4");
            std::fs::write(&clip, b"clip").unwrap();
            std::fs::write(clip_metadata_path(&clip), b"{").unwrap();
            let members = vec![GroupMember::test(clip.to_str().unwrap(), 1)];

            assert!(persist_group_order(dir.path(), &members).is_err());
            assert_eq!(std::fs::read(clip_metadata_path(&clip)).unwrap(), b"{");
        }
        #[test]
    fn failed_ungroup_preserves_membership_and_compilation() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = clipline_test_utils::TestDir::new("clipline-groups", "locked-ungroup");
        let clip = dir.path().join("clip.mp4");
        let compilation = dir.path().join("highlights-compilation.mp4");
        std::fs::write(&clip, b"clip").unwrap();
        std::fs::write(&compilation, b"compiled").unwrap();
        let member = ClipMetadata {
            group: Some(ClipGroup { name: "Highlights".into(), order: 2 }),
            ..Default::default()
        };
        write_clip_metadata(&clip, &member).unwrap();
        write_clip_metadata(&compilation, &ClipMetadata {
            kind: Some("compilation".into()),
            source_group: Some("Highlights".into()),
            ..Default::default()
        }).unwrap();
        let _locked = std::fs::OpenOptions::new().read(true).share_mode(1)
            .open(clip_metadata_path(&clip)).unwrap();

        assert!(remove_from_group_file(dir.path(), &clip).is_err());
        assert_eq!(read_clip_metadata(&clip).unwrap().group, member.group);
        assert_eq!(std::fs::read(&compilation).unwrap(), b"compiled");
        assert!(clip_metadata_path(&compilation).is_file());
    }

    #[test]
    fn removing_a_member_clears_its_group_metadata_and_compilations() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "ungroup");
        let clip = dir.path().join("clip.mp4");
        let compilation = dir.path().join("highlights-compilation.mp4");
        std::fs::write(&clip, b"clip").unwrap();
        std::fs::write(&compilation, b"compilation").unwrap();
        write_clip_metadata(
            &clip,
            &ClipMetadata {
                title: Some("Keep me".into()),
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 2,
                }),
                ..ClipMetadata::default()
            },
        )
        .unwrap();
        write_clip_metadata(
            &compilation,
            &ClipMetadata {
                kind: Some("compilation".into()),
                source_group: Some("Highlights".into()),
                source_group_fingerprint: Some("old".into()),
                ..ClipMetadata::default()
            },
        )
        .unwrap();
        std::fs::write(compilation.with_extension("markers.json"), b"{}").unwrap();

        remove_from_group_file(dir.path(), &clip).unwrap();
        let metadata = read_clip_metadata(&clip).unwrap();
        assert_eq!(metadata.title.as_deref(), Some("Keep me"));
        assert_eq!(metadata.group, None);
        assert!(!compilation.exists());
        assert!(!clip_metadata_path(&compilation).exists());
        assert!(!compilation.with_extension("markers.json").exists());
    }

    #[test]
    fn adding_clips_appends_them_to_a_group_and_invalidates_its_compilation() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "add-to-group");
        let existing = dir.path().join("existing.mp4");
        let fresh_a = dir.path().join("a.mp4");
        let fresh_b = dir.path().join("b.mp4");
        let compilation = dir.path().join("highlights-compilation.mp4");
        for path in [&existing, &fresh_a, &fresh_b, &compilation] {
            std::fs::write(path, b"clip").unwrap();
        }
        write_clip_metadata(
            &existing,
            &ClipMetadata {
                group: Some(ClipGroup {
                    name: "Highlights".into(),
                    order: 4,
                }),
                ..ClipMetadata::default()
            },
        )
        .unwrap();
        for path in [&fresh_a, &fresh_b] {
            write_clip_metadata(
                path,
                &ClipMetadata {
                    title: Some("Keep me".into()),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
        }
        write_clip_metadata(
            &compilation,
            &ClipMetadata {
                kind: Some("compilation".into()),
                source_group: Some("Highlights".into()),
                source_group_fingerprint: Some("old".into()),
                ..ClipMetadata::default()
            },
        )
        .unwrap();

        // The canonical spelling of the existing group wins and order appends.
        add_to_group_file(
            dir.path(),
            "  highlights ",
            &[fresh_a.clone(), fresh_b.clone(), fresh_a.clone()],
        )
        .unwrap();
        let a = read_clip_metadata(&fresh_a).unwrap();
        let b = read_clip_metadata(&fresh_b).unwrap();
        assert_eq!(a.title.as_deref(), Some("Keep me"));
        assert_eq!(a.group, Some(ClipGroup { name: "Highlights".into(), order: 5 }));
        assert_eq!(b.group, Some(ClipGroup { name: "Highlights".into(), order: 6 }));
        assert!(!compilation.exists(), "the stale compilation is removed");

        // Already grouped, generated, unmanaged and empty requests are rejected
        // without touching anything.
        assert!(add_to_group_file(dir.path(), "Other", std::slice::from_ref(&fresh_a))
            .unwrap_err()
            .contains("already in a group"));
        assert!(add_to_group_file(dir.path(), "Highlights", &[]).is_err());
        let unmanaged = dir.path().join("unmanaged.mp4");
        std::fs::write(&unmanaged, b"clip").unwrap();
        assert!(add_to_group_file(dir.path(), "Highlights", &[unmanaged]).is_err());
        assert_eq!(read_clip_metadata(&fresh_b).unwrap().group.unwrap().order, 6);
    }

    #[test]
    fn add_to_group_accepts_a_canonical_clip_under_a_junction_root() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "add-through-junction");
        let clip = dir.write("real/clip.mp4", 8);
        write_clip_metadata(&clip, &ClipMetadata::default()).unwrap();
        let root = dir.path().join("junction");
        let output = std::process::Command::new("cmd")
            .args(["/c", "mklink", "/J"])
            .arg(&root)
            .arg(clip.parent().unwrap())
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let canonical_clip = clip.canonicalize().unwrap();
        let result = add_to_group_file(&root, "Highlights", &[canonical_clip]);
        std::fs::remove_dir(&root).unwrap();
        result.unwrap();
        assert_eq!(read_clip_metadata(&clip).unwrap().group.unwrap().name, "Highlights");
    }

    #[test]
    fn reordering_a_group_invalidates_its_generated_compilations() {
        let dir = clipline_test_utils::TestDir::new("clipline-groups", "reorder-compilation");
        let a = dir.path().join("a.mp4");
        let b = dir.path().join("b.mp4");
        let compilation = dir.path().join("highlights-compilation.mp4");
        for (path, order) in [(&a, 0), (&b, 1)] {
            std::fs::write(path, b"clip").unwrap();
            write_clip_metadata(
                path,
                &ClipMetadata {
                    group: Some(ClipGroup {
                        name: "Highlights".into(),
                        order,
                    }),
                    ..ClipMetadata::default()
                },
            )
            .unwrap();
        }
        std::fs::write(&compilation, b"compilation").unwrap();
        write_clip_metadata(
            &compilation,
            &ClipMetadata {
                kind: Some("compilation".into()),
                source_group: Some("Highlights".into()),
                source_group_fingerprint: Some("old".into()),
                ..ClipMetadata::default()
            },
        )
        .unwrap();

        #[cfg(windows)]
        {
            let second = dir.path().join("second-compilation.mp4");
            std::fs::copy(&compilation, &second).unwrap();
            std::fs::copy(clip_metadata_path(&compilation), clip_metadata_path(&second)).unwrap();
            let compilations = group_compilation_paths_unrecovered(dir.path(), "Highlights").unwrap();
            assert_eq!(compilations.len(), 2);
            for path in &compilations {
                std::fs::write(path.with_extension("markers.json"), b"{}").unwrap();
            }
            let preserved = compilations.iter().flat_map(|path| {
                [path.clone(), clip_metadata_path(path), path.with_extension("markers.json")]
            }).map(|path| {
                let bytes = std::fs::read(&path).unwrap();
                (path, bytes)
            }).collect::<Vec<_>>();

            // Lease the last discovered compilation through a hard-link alias:
            // checking/deleting one at a time would already lose the first one.
            let alias = dir.path().join("upload-source");
            std::fs::hard_link(compilations.last().unwrap(), &alias).unwrap();
            let lease = crate::cloud_upload::UploadSourceLease::acquire(&alias).unwrap();
            assert!(reorder_group_file(dir.path(), "Highlights", &[b.clone(), a.clone()])
                .err().unwrap().contains("uploading"));
            assert!(remove_from_group_file(dir.path(), &a)
                .err().unwrap().contains("uploading"));
            assert_eq!(read_clip_metadata(&a).unwrap().group.unwrap().order, 0);
            assert_eq!(read_clip_metadata(&b).unwrap().group.unwrap().order, 1);
            for (path, bytes) in &preserved {
                assert_eq!(std::fs::read(path).unwrap(), *bytes);
            }
            assert!(!group_order_journal_path(dir.path()).exists());
            assert!(!group_order_committed_path(dir.path()).exists());
            drop(lease);
            std::fs::remove_file(alias).unwrap();

            // A prior commit marker held without delete sharing blocks the final
            // journal rename after the new member metadata has been written.
            use std::os::windows::fs::OpenOptionsExt;
            let committed = group_order_committed_path(dir.path());
            std::fs::write(&committed, br#"{"entries":[]}"#).unwrap();
            let held = std::fs::OpenOptions::new().read(true).share_mode(1)
                .open(&committed).unwrap();
            assert!(reorder_group_file(dir.path(), "Highlights", &[b.clone(), a.clone()]).is_err());
            assert_eq!(read_clip_metadata(&a).unwrap().group.unwrap().order, 0);
            assert_eq!(read_clip_metadata(&b).unwrap().group.unwrap().order, 1);
            for (path, bytes) in &preserved {
                assert_eq!(std::fs::read(path).unwrap(), *bytes);
            }
            assert!(!group_order_journal_path(dir.path()).exists());
            drop(held);
            std::fs::remove_file(committed).unwrap();

            // An external reader is not an app upload lease. Cleanup failure
            // after commit must report success and retain the committed order.
            let held = std::fs::OpenOptions::new().read(true).share_mode(1)
                .open(&compilation).unwrap();
            reorder_group_file(dir.path(), "Highlights", &[b.clone(), a.clone()]).unwrap();
            assert_eq!(read_clip_metadata(&b).unwrap().group.unwrap().order, 0);
            assert_eq!(read_clip_metadata(&a).unwrap().group.unwrap().order, 1);
            assert_eq!(std::fs::read(&compilation).unwrap(), b"compilation");
            let clips = list_clips_from_dir(dir.path().to_path_buf()).unwrap().clips;
            let retained = clips.iter().find(|clip| {
                Path::new(&clip.path).file_name() == compilation.file_name()
            }).unwrap();
            assert_eq!(retained.kind, "compilation");
            assert_eq!(retained.source_group.as_deref(), Some("Highlights"));
            assert_eq!(retained.source_group_fingerprint.as_deref(), Some("old"));
            assert!(!second.exists(), "cleanup must continue past a blocked compilation");
            assert!(!group_order_journal_path(dir.path()).exists());
            assert!(!group_order_committed_path(dir.path()).exists());
            recover_group_order_transaction(dir.path()).unwrap();
            assert_eq!(read_clip_metadata(&b).unwrap().group.unwrap().order, 0);
            assert_eq!(read_clip_metadata(&a).unwrap().group.unwrap().order, 1);
            // The cleanup-only, same-order request has the same success contract.
            reorder_group_file(dir.path(), "Highlights", &[b.clone(), a.clone()]).unwrap();
            assert_eq!(std::fs::read(&compilation).unwrap(), b"compilation");
            drop(held);
        }
        reorder_group_file(dir.path(), "Highlights", &[b.clone(), a.clone()]).unwrap();

        assert!(!compilation.exists());
        assert_eq!(read_clip_metadata(&b).unwrap().group.unwrap().order, 0);
        assert_eq!(read_clip_metadata(&a).unwrap().group.unwrap().order, 1);
    }

}
