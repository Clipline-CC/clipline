//! Folders hold clips in the Library. Each clip's own metadata says which
//! folder it is in; this store keeps what belongs to the folder itself, so a
//! folder can be empty, pinned or a favorite.

use super::groups::{
    apply_folder_change_unlocked, apply_group_updates_unlocked, group_name_key,
    group_order_journal_path, modified_unix, normalized_group_name,
    recover_group_order_transaction_unlocked, reordered_members, scan_group,
    windows_clip_path_key, GroupMember, GroupUpdate,
};
use super::*;
use std::sync::MutexGuard;

const FOLDERS_FILE: &str = ".clipline-folders.json";

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FolderInfo {
    pub name: String,
    pub pinned: bool,
    pub favorite: bool,
    pub created_unix: u64,
}

impl FolderInfo {
    fn new(name: String, created_unix: u64) -> Self {
        Self {
            name,
            pinned: true,
            favorite: false,
            created_unix,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct FolderStore {
    folders: Vec<FolderInfo>,
}

impl FolderStore {
    pub(super) fn load(root: &Path) -> Result<Self, String> {
        util::read_json_sidecar(&root.join(FOLDERS_FILE))
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("Clipline could not read its folder list. {error}"))
    }

    pub(super) fn save(&self, root: &Path) -> Result<(), String> {
        let bytes = util::serialize_json_sidecar(self)?;
        write_sidecar_bytes_atomically(&root.join(FOLDERS_FILE), &bytes)
            .map_err(|error| format!("Clipline could not save its folder list. {error}"))
    }

    fn position(&self, name: &str) -> Option<usize> {
        let key = group_name_key(name);
        self.folders
            .iter()
            .position(|folder| group_name_key(&folder.name) == key)
    }

    /// Find a folder, adding it first when only its clips know about it.
    fn adopt(&mut self, name: &str, members: &[GroupMember]) -> Option<usize> {
        self.position(name).or_else(|| {
            let created = members.iter().map(|member| member.modified_unix).min()?;
            self.folders
                .push(FolderInfo::new(members[0].group.name.clone(), created));
            Some(self.folders.len() - 1)
        })
    }

    fn find(&mut self, root: &Path, name: &str) -> Result<Option<usize>, String> {
        match self.position(name) {
            Some(index) => Ok(Some(index)),
            None => Ok(self.adopt(name, &scan_group(root, name)?.0)),
        }
    }

    /// Keep the folder a clip is leaving, even when this was its last clip.
    fn keep_folder_of(&mut self, clip: &Path, group: &ClipGroup) {
        if self.position(&group.name).is_none() {
            let created = std::fs::metadata(clip).map_or(0, |file| modified_unix(&file));
            self.folders
                .push(FolderInfo::new(group.name.clone(), created));
        }
    }
}

/// Favorite folders, as auto-delete sees them for one run.
pub(crate) struct FolderProtection {
    /// Keys of the favorite folders; `None` when the store can't be read.
    favorites: Option<HashSet<String>>,
}

impl FolderProtection {
    pub(crate) fn load(root: &Path) -> Self {
        let favorites = match FolderStore::load(root) {
            Ok(store) => Some(
                store
                    .folders
                    .iter()
                    .filter(|folder| folder.favorite)
                    .map(|folder| group_name_key(&folder.name))
                    .collect(),
            ),
            Err(error) => {
                tracing::warn!(event = "folder_store_unreadable", %error);
                None
            }
        };
        Self { favorites }
    }

    /// A clip whose metadata can't be read might be in a protected folder.
    pub(crate) fn covers(&self, metadata: &Result<Option<ClipMetadata>, String>) -> bool {
        let group = match metadata {
            Ok(metadata) => metadata.as_ref().and_then(|metadata| metadata.group.as_ref()),
            Err(_) => return self.favorites.as_ref().is_none_or(|keys| !keys.is_empty()),
        };
        group.is_some_and(|group| {
            self.favorites
                .as_ref()
                .is_none_or(|keys| keys.contains(&group_name_key(&group.name)))
        })
    }
}

/// Fill in the folders of a finished scan and remember the ones that only clip
/// metadata knew. Call under the clip mutation lock.
pub(super) fn add_folders_to_scan_unlocked(root: &Path, scan: &mut LocalClipScan) {
    let (mut store, readable) = match FolderStore::load(root) {
        Ok(store) => (store, true),
        Err(error) => {
            tracing::warn!(event = "folder_store_unreadable", %error);
            scan.warnings.push(error);
            (FolderStore::default(), false)
        }
    };
    let known = store.folders.len();
    let mut by_key: HashMap<String, usize> = store
        .folders
        .iter()
        .enumerate()
        .map(|(index, folder)| (group_name_key(&folder.name), index))
        .collect();
    for clip in &mut scan.clips {
        let Some(group) = &mut clip.group else {
            continue;
        };
        let index = *by_key.entry(group_name_key(&group.name)).or_insert_with(|| {
            store
                .folders
                .push(FolderInfo::new(group.name.clone(), clip.modified_unix));
            store.folders.len() - 1
        });
        let folder = &mut store.folders[index];
        if index >= known {
            folder.created_unix = folder.created_unix.min(clip.modified_unix);
        }
        // Clips can carry older spellings; the folder's own name is the one shown.
        if group.name != folder.name {
            group.name.clone_from(&folder.name);
        }
    }
    if readable && store.folders.len() > known {
        if let Err(error) = store.save(root) {
            tracing::warn!(event = "folder_store_save_failed", %error);
            scan.warnings.push(error);
        }
    }
    scan.folders = store.folders;
}

/// Lock the Library and load its folders. Clip paths are validated against the
/// returned canonical root, so a media folder behind a junction works too.
fn open_folders(root: &Path) -> Result<(MutexGuard<'static, ()>, PathBuf, FolderStore), String> {
    let guard = crate::gc::lock_clip_mutations();
    let canonical = canonical_media_root(root)?;
    recover_group_order_transaction_unlocked(&canonical)?;
    let store = FolderStore::load(&canonical)?;
    Ok((guard, canonical, store))
}

fn validated_clips(root: &Path, canonical: &Path, paths: &[String]) -> Result<Vec<PathBuf>, String> {
    if paths.is_empty() {
        return Err("choose at least one clip".into());
    }
    paths
        .iter()
        .map(|path| validate_clip_path_from_canonical_root(root, canonical, path))
        .collect()
}

/// Save new folder entries before the clips that will point at them.
fn save_then_update_clips(
    root: &Path,
    before: &FolderStore,
    store: &FolderStore,
    updates: Vec<GroupUpdate>,
) -> Result<(), String> {
    let changed = before != store;
    if changed {
        store.save(root)?;
    }
    let Err(error) = apply_group_updates_unlocked(root, updates) else {
        return Ok(());
    };
    // Clips still waiting for their rollback may point at the new entry.
    if changed && !group_order_journal_path(root).exists() {
        if let Err(error) = before.save(root) {
            tracing::warn!(event = "folder_store_restore_failed", %error);
        }
    }
    Err(error)
}

const MISSING_FOLDER: &str = "this folder no longer exists";

fn taken(name: &str) -> String {
    format!("a folder named \"{name}\" already exists")
}

fn create_folder_file(root: &Path, name: &str) -> Result<FolderInfo, String> {
    let name = normalized_group_name(name)?;
    let (_guard, root, mut store) = open_folders(root)?;
    if let Some(index) = store.find(&root, &name)? {
        return Err(taken(&store.folders[index].name));
    }
    let folder = FolderInfo::new(name, util::unix_now());
    store.folders.push(folder.clone());
    store.save(&root)?;
    Ok(folder)
}

fn update_folder_file(
    root: &Path,
    name: &str,
    pinned: Option<bool>,
    favorite: Option<bool>,
) -> Result<FolderInfo, String> {
    let (_guard, root, mut store) = open_folders(root)?;
    let index = store.find(&root, name)?.ok_or(MISSING_FOLDER)?;
    let folder = &mut store.folders[index];
    folder.pinned = pinned.unwrap_or(folder.pinned);
    folder.favorite = favorite.unwrap_or(folder.favorite);
    let folder = folder.clone();
    store.save(&root)?;
    Ok(folder)
}

/// Both entries exist while the clips change, so an interruption can leave an
/// empty folder behind but never a favorite's clips without protection.
fn rename_folder_file(root: &Path, name: &str, new_name: &str) -> Result<FolderInfo, String> {
    let new_name = normalized_group_name(new_name)?;
    let (_guard, root, before) = open_folders(root)?;
    let (members, complete) = scan_group(&root, name)?;
    let mut store = before.clone();
    let old = store.adopt(name, &members).ok_or(MISSING_FOLDER)?;
    let same_key = group_name_key(name) == group_name_key(&new_name);
    if !same_key {
        if let Some(other) = store.find(&root, &new_name)? {
            return Err(taken(&store.folders[other].name));
        }
    }
    let renamed = FolderInfo {
        name: new_name.clone(),
        ..store.folders[old].clone()
    };
    if same_key {
        store.folders[old] = renamed.clone();
    } else {
        store.folders.push(renamed.clone());
    }
    let updates = members
        .into_iter()
        .map(|member| {
            let order = member.group.order;
            member.into_update(Some(ClipGroup {
                name: new_name.clone(),
                order,
            }))
        })
        .collect();
    save_then_update_clips(&root, &before, &store, updates)?;
    // Keep the old entry when a clip that couldn't be checked may still use it.
    if !same_key && complete {
        store.folders.remove(old);
        if let Err(error) = store.save(&root) {
            tracing::warn!(event = "renamed_folder_cleanup_failed", %error);
        }
    }
    Ok(renamed)
}

fn delete_folder_file(root: &Path, name: &str) -> Result<FolderInfo, String> {
    let (_guard, root, before) = open_folders(root)?;
    let (members, complete) = scan_group(&root, name)?;
    // A clip left behind would bring the folder back without its flags.
    if !complete {
        // The app shows this message as it is (`explainError` in feedback.js).
        return Err("Clipline couldn’t check every clip, so it kept this folder. Try again.".into());
    }
    let mut store = before.clone();
    let index = store.adopt(name, &members).ok_or(MISSING_FOLDER)?;
    let deleted = store.folders.remove(index);
    let updates = members
        .into_iter()
        .map(|member| member.into_update(None))
        .collect();
    apply_folder_change_unlocked(&root, updates, Some((&before, &store)))?;
    Ok(deleted)
}

/// Bring a deleted folder back with its flags, before Undo restores its clips.
/// Call under the clip mutation lock.
pub(super) fn restore_folder_unlocked(root: &Path, folder: &FolderInfo) -> Result<(), String> {
    recover_group_order_transaction_unlocked(root)?;
    let mut store = FolderStore::load(root)?;
    match store.position(&folder.name) {
        None => store.folders.push(folder.clone()),
        // The name was reused, so the clips come back into that folder. They
        // must not lose their protection there.
        Some(index) if folder.favorite && !store.folders[index].favorite => {
            store.folders[index].favorite = true;
        }
        Some(_) => return Ok(()),
    }
    store.save(root)
}

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct MovedClip {
    /// The path as the caller spelled it.
    pub path: String,
    pub name: String,
    pub order: u32,
}

fn move_to_folder_file(
    root: &Path,
    name: &str,
    paths: &[String],
) -> Result<Vec<MovedClip>, String> {
    let name = normalized_group_name(name)?;
    let (_guard, canonical, before) = open_folders(root)?;
    let targets = validated_clips(root, &canonical, paths)?;
    let (members, _) = scan_group(&canonical, &name)?;
    let mut store = before.clone();
    let folder = store.adopt(&name, &members).unwrap_or_else(|| {
        store
            .folders
            .push(FolderInfo::new(name.clone(), util::unix_now()));
        store.folders.len() - 1
    });
    let name = store.folders[folder].name.clone();
    let key = group_name_key(&name);
    let mut next_order = members
        .iter()
        .map(|member| member.group.order)
        .max()
        .map_or(Some(0), |order| order.checked_add(1));
    let mut seen = HashSet::with_capacity(targets.len());
    let mut moved = Vec::with_capacity(targets.len());
    let mut updates = Vec::with_capacity(targets.len());
    for (path, target) in paths.iter().zip(targets) {
        if !seen.insert(windows_clip_path_key(&target)) {
            continue;
        }
        // Writing metadata for an imported video would mark it as Clipline's
        // own, and auto-delete could then remove it.
        let previous = read_clip_metadata_checked(&target)?
            .ok_or("Clipline didn't record this video, so it can't be moved into a folder")?;
        if let Some(group) = &previous.group {
            if group_name_key(&group.name) == key {
                continue;
            }
            store.keep_folder_of(&target, group);
        }
        let order = next_order.ok_or("this folder can't take more clips")?;
        next_order = order.checked_add(1);
        moved.push(MovedClip {
            path: path.clone(),
            name: name.clone(),
            order,
        });
        updates.push(GroupUpdate {
            path: target,
            previous,
            group: Some(ClipGroup {
                name: name.clone(),
                order,
            }),
        });
    }
    save_then_update_clips(&canonical, &before, &store, updates)?;
    Ok(moved)
}

fn remove_from_folder_file(root: &Path, paths: &[String]) -> Result<(), String> {
    let (_guard, canonical, before) = open_folders(root)?;
    let targets = validated_clips(root, &canonical, paths)?;
    let mut store = before.clone();
    let mut seen = HashSet::with_capacity(targets.len());
    let mut updates = Vec::with_capacity(targets.len());
    for target in targets {
        if !seen.insert(windows_clip_path_key(&target)) {
            continue;
        }
        let Some(previous) = read_clip_metadata_checked(&target)? else {
            continue;
        };
        let Some(group) = &previous.group else {
            continue;
        };
        store.keep_folder_of(&target, group);
        updates.push(GroupUpdate {
            path: target,
            previous,
            group: None,
        });
    }
    save_then_update_clips(&canonical, &before, &store, updates)
}

#[derive(Debug, PartialEq, serde::Serialize)]
pub struct FolderOrderUpdate {
    /// The path as the caller spelled it.
    pub path: String,
    pub order: u32,
}

fn reorder_folder_file(
    root: &Path,
    name: &str,
    ordered_paths: &[String],
) -> Result<Vec<FolderOrderUpdate>, String> {
    let (_guard, canonical, _) = open_folders(root)?;
    let targets = validated_clips(root, &canonical, ordered_paths)?;
    let members = reordered_members(scan_group(&canonical, name)?.0, &targets)?;
    let order = ordered_paths
        .iter()
        .zip(&members)
        .map(|(path, member)| FolderOrderUpdate {
            path: path.clone(),
            order: member.group.order,
        })
        .collect();
    let updates = members
        .into_iter()
        .map(|member| {
            let group = member.group.clone();
            member.into_update(Some(group))
        })
        .collect();
    apply_group_updates_unlocked(&canonical, updates)?;
    Ok(order)
}

async fn in_library<T: Send + 'static>(
    settings: &StorageSettings,
    work: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let media_dir = settings.media_dir();
    crate::ipc::async_runtime::spawn_blocking(move || work(&clips_dir(&media_dir)?))
        .await
        .map_err(|error| format!("folder task: {error}"))?
}

#[crate::ipc::command]
pub async fn create_folder(
    name: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<FolderInfo, String> {
    in_library(&settings, move |root| create_folder_file(root, &name)).await
}

#[crate::ipc::command]
pub async fn update_folder(
    name: String,
    pinned: Option<bool>,
    favorite: Option<bool>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<FolderInfo, String> {
    in_library(&settings, move |root| {
        update_folder_file(root, &name, pinned, favorite)
    })
    .await
}

#[crate::ipc::command]
pub async fn rename_folder(
    name: String,
    new_name: String,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<FolderInfo, String> {
    in_library(&settings, move |root| {
        rename_folder_file(root, &name, &new_name)
    })
    .await
}

#[crate::ipc::command]
pub async fn delete_folder(
    name: String,
    undo_token: Option<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<(), String> {
    in_library(&settings, move |root| {
        let folder = delete_folder_file(root, &name)?;
        if let Some(token) = undo_token {
            super::delete::add_folder_to_undo(&token, folder);
        }
        Ok(())
    })
    .await
}

#[crate::ipc::command]
pub async fn move_to_folder(
    name: String,
    paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<Vec<MovedClip>, String> {
    in_library(&settings, move |root| {
        move_to_folder_file(root, &name, &paths)
    })
    .await
}

#[crate::ipc::command]
pub async fn remove_from_folder(
    paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<(), String> {
    in_library(&settings, move |root| remove_from_folder_file(root, &paths)).await
}

#[crate::ipc::command]
pub async fn reorder_folder(
    name: String,
    ordered_paths: Vec<String>,
    settings: crate::ipc::State<'_, StorageSettings>,
) -> Result<Vec<FolderOrderUpdate>, String> {
    in_library(&settings, move |root| {
        reorder_folder_file(root, &name, &ordered_paths)
    })
    .await
}

#[cfg(test)]
#[path = "folders_tests.rs"]
mod tests;
