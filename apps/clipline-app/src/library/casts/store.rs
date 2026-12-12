//! One private checkpoint per video. Never modify the recording's marker
//! file or copy key bindings into the cache. Only the background job writes.
use super::*;
use crate::owned_file::sha256_hex;
use clipline_events::LeagueAction;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Bump when HUD signals, timing, block boundaries or cast semantics change.
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    version: u32,
    fingerprint: String,
    blocks: BTreeMap<u32, SavedBlock>,
}

#[derive(Serialize, Deserialize)]
struct SavedBlock {
    calibrated: bool,
    casts: Vec<SavedCast>,
}

#[derive(Serialize, Deserialize)]
struct SavedCast {
    frame: u32,
    source: usize,
    alternate: bool,
}

fn action(profile: Profile, input: LeagueAction, alternate: bool) -> Option<LeagueAction> {
    use LeagueAction::*;
    if !alternate {
        return Some(input);
    }
    Some(match (profile, input) {
        (Profile::LeeSin, Q) => RecastQ,
        (Profile::LeeSin, W) => RecastW,
        (Profile::LeeSin, E) => RecastE,
        (Profile::Gnar, Q) => MegaQ,
        (Profile::Gnar, W) => MegaW,
        (Profile::Gnar, E) => MegaE,
        _ => return None,
    })
}

pub(super) struct Snapshot<'a> {
    path: PathBuf,
    clip: &'a Path,
    video: VideoStamp,
    inputs: &'a [LeagueInput],
    profile: Profile,
    data: Checkpoint,
}

impl<'a> Snapshot<'a> {
    pub(super) fn open(
        clip: &'a Path,
        inputs: &'a [LeagueInput],
        profile: Profile,
    ) -> Option<Self> {
        let root = crate::settings::persistence::local_cache_base().join("combo-analysis");
        Self::open_in(&root, clip, inputs, profile)
    }

    pub(super) fn open_in(
        root: &Path,
        clip: &'a Path,
        inputs: &'a [LeagueInput],
        profile: Profile,
    ) -> Option<Self> {
        if inputs.is_empty() {
            return None;
        }
        let video = stamp(clip)?;
        // Normal and extended Windows paths must share one checkpoint.
        let canonical = clip.canonicalize().ok()?;
        let id = sha256_hex(canonical.as_os_str().as_encoded_bytes());
        let path = root.join(format!("{id}.json"));
        let fingerprint =
            sha256_hex(&serde_json::to_vec(&(&id, &video, format!("{profile:?}"), inputs)).ok()?);
        let data = util::read_json_sidecar::<Checkpoint>(&path)
            .ok()
            .flatten()
            .filter(|file| file.version == VERSION && file.fingerprint == fingerprint)
            .unwrap_or_else(|| Checkpoint {
                version: VERSION,
                fingerprint,
                blocks: BTreeMap::new(),
            });
        Some(Self {
            path,
            clip,
            video,
            inputs,
            profile,
            data,
        })
    }

    pub(super) fn get(&self, block: u32) -> Option<Analysis> {
        let saved = self.data.blocks.get(&block)?;
        if block >= 86400 / BLOCK
            || (!saved.calibrated && !saved.casts.is_empty())
            || saved.casts.len() > self.inputs.len()
        {
            return None;
        }
        let mut casts = Vec::with_capacity(saved.casts.len());
        let mut previous = 0;
        for entry in &saved.casts {
            let input = self.inputs.get(entry.source)?;
            let t_s = f64::from(entry.frame) / FPS as f64;
            if entry.frame < previous
                || entry.frame / (FPS as u32 * BLOCK) != block
                || !(-0.05..=self.profile.lookback(Some(input.action)) + 0.001)
                    .contains(&(t_s - input.t_s))
            {
                return None;
            }
            previous = entry.frame;
            casts.push(LeagueInput {
                t_s,
                action: action(self.profile, input.action, entry.alternate)?,
                binding: input.binding.clone(),
            });
        }
        Some(Analysis {
            calibrated: saved.calibrated,
            casts,
        })
    }

    fn encode(&self, cast: &LeagueInput) -> Result<SavedCast, String> {
        let end = self.inputs.partition_point(|i| i.t_s <= cast.t_s + 0.05);
        let candidate = self.inputs[..end]
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, i)| i.t_s >= cast.t_s - 3.01)
            .find(|(_, i)| {
                i.binding == cast.binding
                    && (cast.action == i.action
                        || action(self.profile, i.action, true) == Some(cast.action))
            });
        let (source, input) = candidate.ok_or("No source for detected cast")?;
        Ok(SavedCast {
            frame: (cast.t_s * FPS as f64).round() as u32,
            source,
            alternate: input.action != cast.action,
        })
    }

    pub(super) fn save(&mut self, block: u32, result: &Analysis) -> Result<(), String> {
        let casts = result
            .casts
            .iter()
            .map(|c| self.encode(c))
            .collect::<Result<_, _>>()?;
        self.data.blocks.insert(
            block,
            SavedBlock {
                calibrated: result.calibrated,
                casts,
            },
        );
        if self.get(block).is_none() {
            return Err("Invalid analysis block".into());
        }
        let bytes = serde_json::to_vec(&self.data).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > util::MAX_JSON_SIDECAR_BYTES {
            return Err("Analysis too large".into());
        }
        std::fs::create_dir_all(self.path.parent().unwrap()).map_err(|e| e.to_string())?;
        let tmp = self
            .path
            .with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let file = std::fs::File::create_new(&tmp).map_err(|e| e.to_string())?;
        let publish = move |mut file: std::fs::File, tmp: &Path| -> io::Result<()> {
            file.write_all(&bytes)?;
            drop(file);
            if stamp(self.clip).as_ref() != Some(&self.video) {
                return Err(io::Error::other("Recording changed"));
            }
            crate::windows::replace_file(tmp, &self.path)
        };
        let result = publish(file, &tmp);
        if result.is_err() {
            let _ = std::fs::remove_file(tmp);
        }
        result.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipline_events::LeagueAction::*;
    use clipline_test_utils::TestDir;

    fn input(t_s: f64) -> LeagueInput {
        LeagueInput {
            t_s,
            action: Q,
            binding: "Shift+Q".into(),
        }
    }

    #[test]
    fn checkpoint_restores_confirmed_forms_and_unreadable_blocks_without_keys() {
        let dir = TestDir::new("combo", "restore");
        let clip = dir.path().join("game.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [input(1.), input(12.1)];
        let open = || Snapshot::open_in(dir.path(), &clip, &keys, Profile::LeeSin).unwrap();
        let mut file = open();
        let cast = LeagueInput {
            action: RecastQ,
            ..input(1.25)
        };
        file.save(
            0,
            &Analysis {
                calibrated: true,
                casts: vec![cast.clone()],
            },
        )
        .unwrap();
        file.save(1, &Analysis::default()).unwrap();
        assert!(!std::fs::read_to_string(&file.path)
            .unwrap()
            .contains("Shift+Q"));
        let reopened = open();
        assert_eq!(reopened.get(0).unwrap().casts, [cast]);
        assert!(!reopened.get(1).unwrap().calibrated);
        assert!(reopened.get(2).is_none());
    }

    #[test]
    fn stale_version_changed_inputs_and_video_replacement_force_analysis() {
        let dir = TestDir::new("combo", "stale");
        let clip = dir.path().join("match.mp4");
        std::fs::write(&clip, b"fixture").unwrap();
        let keys = [input(1.)];
        let open = || Snapshot::open_in(dir.path(), &clip, &keys, Profile::Gnar).unwrap();
        let mut file = open();
        let block = Analysis {
            calibrated: true,
            casts: vec![LeagueInput {
                action: MegaQ,
                ..input(1.25)
            }],
        };
        file.save(0, &block).unwrap();
        assert_eq!(open().get(0).unwrap().casts, block.casts);
        assert!(
            Snapshot::open_in(dir.path(), &clip, &[input(1.1)], Profile::Gnar)
                .unwrap()
                .get(0)
                .is_none()
        );
        assert!(
            Snapshot::open_in(dir.path(), &clip, &keys, Profile::Standard)
                .unwrap()
                .get(0)
                .is_none()
        );
        let bytes = std::fs::read(&file.path).unwrap();
        let mut old: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        old["version"] = 0.into();
        std::fs::write(&file.path, old.to_string()).unwrap();
        assert!(open().get(0).is_none());
        std::fs::write(&file.path, b"{").unwrap();
        assert!(open().get(0).is_none());
        std::fs::write(&file.path, &bytes).unwrap();
        std::fs::write(&clip, b"replacement").unwrap();
        assert!(open().get(0).is_none());
        assert!(file.save(0, &block).is_err());
        assert_eq!(std::fs::read(file.path).unwrap(), bytes);
    }
}
