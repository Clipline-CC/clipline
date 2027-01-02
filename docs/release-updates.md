# Clipline Updates

Clipline checks a channel- and installer-specific manifest uploaded as a GitHub Release asset.
All installers use the same Tauri-compatible updater signature format and public key.

## Storage quota behavior

Saved-media quotas stay non-destructive by default: when an install reaches its configured
quota, recording and replay saves pause until the user deletes media or raises the quota.
Settings → Storage can opt into oldest-first auto-delete of managed clips before that lock.
Clipline retains all non-empty recordings, including short osu! sessions that older builds
discarded as startup transients.

## Nightly

The enabled channel is Nightly:

```text
https://github.com/Clipline-CC/clipline/releases/download/nightly/latest.json
```

Each nightly ships three installer variants built from the same commit:

- **Regular** (`Clipline_<ver>_x64-setup.exe`) — embeds the WebView2 Evergreen
  bootstrapper; small download.
- **Standalone** (`Clipline_<ver>_x64-standalone-setup.exe`) — bundles the
  WebView2 Fixed Version runtime inside the install folder, for users who do
  not want the system-wide WebView2 runtime. Nothing WebView2-related is
  installed system-wide. Nearly all of the installer is this runtime. Nightly
  packs it with bzip2, which takes about two minutes instead of ten and makes
  the installer a quarter larger. Stable keeps LZMA.

- **Clipline Electron** (`Clipline_<ver>_x64-electron-setup.exe`) — includes Chromium
  instead of using WebView2. This is a separate download, not a prerequisite for Tauri.

The default, lightweight Tauri installer uses `latest.json`; Tauri Standalone uses
`latest-standalone.json`. Clipline Electron uses `latest-electron.json` in the same
release. Changing update channels keeps the installed variant.

The standalone runtime is deployed flat to `<install dir>\wv2`. Tauri uses
`webviewInstallMode.path` both as the build-time source folder and as the
runtime folder relative to the executable, so the staging folder name is the
deployed name. Keep it short: on at least one AMD driver (RX 6700 XT) the
sandboxed GPU process crashes once the runtime folder reaches 168 characters,
and Chromium's software fallback cannot decode HEVC. With `wv2`, install
directories up to 163 characters keep the GPU; the old
`webview2-fixed\Microsoft.WebView2.FixedVersionRuntime.<ver>.x64` layout broke
at 96.

The standalone installer compiles `windows/hooks-standalone.nsh`, which
enables the Fixed Version parts of the shared `windows/hooks.nsh`. On every
install, update and reinstall, its postinstall hook runs
`$SYSDIR\icacls.exe <install dir>\wv2 /grant *S-1-15-2-2:(OI)(CI)(RX) *S-1-15-2-1:(OI)(CI)(RX)`.
Microsoft requires this on Windows 10 for Fixed Version 120+, whose renderer
runs in an AppContainer. A failed grant on Windows 10 offers Retry/Cancel and
then aborts the install (silent installs abort with exit code 2), because the
app's window cannot open without it. Windows 11 is unaffected, so a failure
there only logs a warning. Volumes without ACLs (FAT32, exFAT) are skipped.

Tauri's updater runs the new installer with `/UPDATE`, which overwrites files
but never runs the old uninstaller, so resources a release drops stay on disk.
The hooks therefore own runtime cleanup: the standalone preinstall closes
Clipline and empties `wv2` so it holds exactly the new runtime; both variants'
postinstall removes the legacy `webview2-fixed` folder (~700 MB per orphaned
version), and the regular variant also removes a `wv2` left by a standalone
install it replaced; the uninstaller removes both folders. Removal never
follows links (NSIS's `RMDir /r` does, so the hooks walk the tree) and only
touches those two exact folders inside the install directory.

### Agent runbook: “make a new Nightly release”

When the user asks for a new Nightly, carry out this entire sequence:

1. Confirm the intended feature PRs are merged into `develop` with green Ubuntu and Windows CI.
2. Read the current rolling `nightly/latest.json` and the published Stable manifest. Choose the
   next unused patch above both feeds, including any Stable hotfix, and create the
   usual unticked release plan in `docs/superpowers/plans/`.
3. Update `apps/clipline-app/Cargo.toml`, the `clipline-app` entry in `Cargo.lock`, and
   `apps/clipline-app/tauri.conf.json` to that exact version.
4. Re-review the current Microsoft WebView2 Fixed Version release even when the pinned version is
   unchanged. Refresh `reviewed_on` / `review_due_on`; when the runtime changes, update its exact
   CAB URL, size, SHA-256 and archive name together. `tauri.standalone.conf.json` stays on the
   unversioned `wv2` folder; the verifier checks the staged runtime's file version instead.
5. Run `scripts/verify-webview2-runtime.ps1`, `cargo test --workspace`, and
   `cargo clippy --workspace --all-targets -- -D warnings`. Confirm the release-only diff contains
   no accidental product changes.
6. Commit and push the release metadata on a branch, open a PR into `develop`, and merge after
   Ubuntu and Windows CI passes. Do not tag a feature branch or a commit that is not yet contained
   in remote `develop`.
7. Create and push the immutable `nightly-v<version>` tag at that exact release commit.
8. Watch the **Nightly Release** GitHub Action and review the unsigned inputs: tag, commit, versions,
   workflow changes, release notes, and WebView2 and FFmpeg hashes against the pins. If everything
   matches, approve its `release-signing` environment gate. Dain's request for a new Nightly covers
   this approval. If anything is unexpected, leave the gate closed and ask Dain. Stable and FFmpeg
   runtime releases still need Dain's own approval. Do not manually replace the rolling `nightly`
   tag or upload assets while the action is running.
9. Confirm `gh release view nightly` targets the release commit and exposes exactly ten assets.
   The action already redownloads and hashes every public asset; treat a failed verification as a
   failed release even if GitHub shows a prerelease.
10. Record the published commit, release URL, version, and verification result in `handoff.md`, then
    report the outcome to the user.

For a transient Actions failure, rerun the same tag workflow. If the release inputs or code need a
new commit, bump to the next patch version and create a new tag; never force-move an existing
`nightly-v<version>` tag. If a failure happens during final promotion, inspect the rolling
`nightly` release before retrying so an already-published release is not replaced unnecessarily.

Nightly publication is automatic from the version tag. After the release commit is on `develop`,
the final trigger is:

```powershell
git switch develop
git pull --ff-only origin develop
$version = (Get-Content apps/clipline-app/tauri.conf.json -Raw | ConvertFrom-Json).version
git tag "nightly-v$version"
git push origin "nightly-v$version"
```

`.github/workflows/nightly.yml` rejects tags whose version does not exactly match Cargo,
Cargo.lock, and Tauri, tags outside `develop`, and version regressions. It runs workspace tests and
Clippy. Once the tag is validated, `_build-release.yml` compiles the three variants with
`CLIPLINE_DEFAULT_UPDATE_CHANNEL=nightly` side by side, each on its own fresh GitHub-hosted
Windows runner. The Electron job also builds the plugin worker for the two Tauri installers,
which only need its path to compile. Review the tag, commit, workflow changes, build results and the
unsigned bundle inputs before approving `release-signing`. That approval covers both Windows
Authenticode and updater signing for all three installers.

`_sign-release.yml` checks out the tagged commit and fetches the build artifact by ID. It checks
runtime inputs against the committed pins and uses the pinned Tauri CLI for both Tauri bundles.
Azure Artifact Signing timestamps and signs the Tauri app, plugin host, NSIS components,
uninstaller and setup during bundling. Electron is packaged in the unprivileged build job
using `npm ci` and `scripts/build-electron.ps1 -Release`; only its final NSIS installer
receives Clipline Authenticode signing. Each variant gets its own OIDC login. After logout
and verification of all three setups and both extracted Tauri payloads, the updater signer
signs the final setup bytes. Separate unprivileged Windows jobs check each manifest's URL
and signature against the installer and configured public key, install the variant, and
check the installed app, worker and uninstaller. All ten assets (three installers, three
`.sig` files, three manifests and release notes) are uploaded to a draft staging
release before the action replaces the rolling `nightly` release. The published assets are then
downloaded again and compared byte-for-byte with the staged build.

The workflow needs `TAURI_SIGNING_PRIVATE_KEY` only as a `release-signing` environment secret; the key has no
password, so `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` may remain unset. The version tag remains as an
immutable audit marker while the separate `nightly` tag continues moving for installed clients.

Both release callers explicitly map these two optional secrets into the reusable signer. Keep
that routing even though the caller has no environment key: GitHub needs it to resolve the
callee's environment secrets after approval. Do not replace it with broad `secrets: inherit`.
Keep the signer's password argument quoted so an unset password is passed as an empty argument.

Nightly and Stable call `_release-notes.yml` in a separate job because GitHub's
`generate-notes` endpoint requires `contents: write`. That job runs without checkout
or signing credentials. The protected job downloads the Markdown artifact by ID
and copies only `notes.md` into the unsigned inputs. Review it with the three
`clipline-<channel>-unsigned-*` artifacts before signing.
When the API fails or returns blank notes, the job logs a warning and uses the
channel's fallback text.

The release must include `latest.json`, `latest-standalone.json` and
`latest-electron.json`. A WebView2 Fixed Version review is required for
every standalone release and at least every 30 days. Compare the official
release notes with the pinned version, update `webview2-fixed-runtime.json`,
stage the matching runtime (`scripts/stage-webview2-runtime.ps1` extracts the
CAB's versioned root into `apps/clipline-app/wv2`), and run the preflight
above with `-RequirePayload`, which also checks `msedgewebview2.exe`'s file
version against the manifest. Before publication,
play an H.264/Opus clip through its end in the standalone build and confirm the
HEVC/AV1 capability probes still enable only codecs that the runtime can play.

### Azure identity and approval

The Entra federated credential for `clipline-signing` must match the GitHub OIDC subject
`repo:Clipline-CC@318008469/clipline@1265421354:environment:release-signing` exactly, including
both numeric IDs. The name-only subject fails with `AADSTS700213`. Keep the Certificate Profile
Signer role scoped to the `Clipline` Public Trust profile in account `clipline`. The protected
environment supplies `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID`,
`ARTIFACT_SIGNING_ENDPOINT`, `ARTIFACT_SIGNING_ACCOUNT` and `ARTIFACT_SIGNING_PROFILE`.

Check Identity Validation in the Azure portal and renew during the 60 days before expiration.
If it lapses, pause releases and submit a new validation. Once approved, confirm that the profile
uses the new validation and that the expected signer subject still matches the verification
scripts. Follow [Microsoft's renewal guidance](https://learn.microsoft.com/azure/artifact-signing/how-to-renew-identity-validation)
if the profile needs to be reissued. Retry the protected job only after verifying the configuration.
Any required code change needs a new release commit and tag.

### Publish a signed FFmpeg runtime

1. Review the retained LGPL-shared build, source, license and configuration. Pin its exact URLs,
   sizes, archive and file digests in `apps/clipline-app/ffmpeg-upstream.json` through a PR to
   `develop`. Never use BtbN's floating `latest` asset.
2. After checks and merge, create the next unused `ffmpeg-runtime-<n>` tag at the reviewed
   `origin/develop` commit, starting at 1. Push only that tag. Have Dain review and approve
   the **FFmpeg Runtime Release** run in `release-signing`. This job only needs Azure signing.
3. Wait for `ffmpeg-runtime.yml` to verify the upstream archive, sign and verify all eight PE
   files, publish a non-latest prerelease and verify its public downloads against `SHA256SUMS`.
   Keep the tag and assets permanently. Installed versions still fetch those URLs.
4. In a second PR, apply the run summary's `manifest-fragment.json` and `published_at` to
   `apps/clipline-app/ffmpeg-runtime.json`. Preserve the previous release tag, SHA-256 of the
   exact shipped manifest bytes and staged file names, sizes and hashes under `supersedes`.
   Stage the signed archive with `scripts/stage-ffmpeg-resource.ps1` and run
   `scripts/verify-ffmpeg-resource.ps1`. Review the resulting provenance and update the pin tests.
   The staged `apps/clipline-app/ffmpeg/` binaries stay out of Git.

**Regular installer** no longer embeds `ffmpeg/` (slim-core on-demand runtime).
Do **not** stage FFmpeg before a regular `cargo tauri build` if you are measuring
the lightweight SKU. Measured regular setup after the drop: **9.35 MiB**.

**Standalone / offline SKU** still lists `ffmpeg/` in `tauri.standalone.conf.json`.
For that build only: stage with `scripts/stage-ffmpeg-resource.ps1`, then run
`cargo tauri build --config tauri.standalone.conf.json`; its standalone-only
`beforeBundleCommand` runs `scripts/verify-ffmpeg-resource.ps1` automatically.
The regular `tauri.conf.json` no longer runs `beforeBundleCommand` verify-ffmpeg.
The active tag-triggered GitHub Actions workflow performs this ordering automatically.

CI runs on PRs and pushes to both release branches. `develop` requires a PR and passing
`test (ubuntu-latest)` / `test (windows-latest)` checks. Both branches reject force-pushes and
deletion; only the maintainer can create version tags, and existing version tags are immutable.

If `beforeBundleCommand` fails with `Get-FileHash` not recognized, run `cargo tauri build`
from bash rather than pwsh. Do not bypass the verification script to work around the shell.

After publishing, verify what is actually downloadable rather than what was
staged: fetch each asset from its public URL, confirm the bytes match the staged
installers, and check that the signature **in each manifest** validates the
downloaded bytes under the `pubkey` in `tauri.conf.json`. That is precisely what
the updater does, and it catches a mismatched, stale, or crossed-over signature
that per-file checks miss.

## Signing

The updater public key is committed in `apps/clipline-app/tauri.conf.json`.
The matching private key was generated locally at:

```text
.local-secrets/clipline-updater.key
```

Add the private key contents to the `release-signing` environment secret, then remove the
repository-level secret. Environment access is limited to versioned release tags and requires
the maintainer's approval. Benchmark jobs generate throwaway keys and receive no signing secrets:

```text
TAURI_SIGNING_PRIVATE_KEY
```

The generated key has no password, so `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` can
be omitted or left empty.

If this private key is lost, future update bundles cannot be signed for
currently installed builds. Generate a new key only when you are ready to rotate
the public key in the app.

### Rotation after the benchmark exposure

The original key was exposed to third-party benchmark runners. Treat rotation as pending until
both Stable and Nightly clients can reach an old-key-signed bridge release. Generate a new key
outside CI; ship its public key in that bridge, while signing the bridge installers with the old
key. Keep the bridge manifests available on both channels long enough for existing clients to
upgrade. Then replace the protected environment's key and sign subsequent releases with the new
key. Clients that missed the bridge need a separately retained old-key-signed bridge manifest
or a manual installer; replacing the rolling manifest immediately would strand those clients.
Do not overwrite the current key or public key during a routine hardening change.

## Stable

The enabled Stable endpoint is GitHub's latest non-prerelease:

```text
https://github.com/Clipline-CC/clipline/releases/latest/download/latest.json
```

Standalone installs use `latest-standalone.json` and Clipline Electron uses
`latest-electron.json` at the same latest URL. Settings → General →
Updates exposes **Nightly** and **Stable**. A fresh install starts on the channel its package
tracks (`CLIPLINE_DEFAULT_UPDATE_CHANNEL` baked by the release workflow: Stable installers default
to Stable, Nightly installers and local dev builds to Nightly), and a saved choice always wins;
legacy settings files written before the channel existed stay on Nightly. `STABLE_CHANNEL_ENABLED`
in `apps/clipline-app/src/updates.rs` is the compile-time gate for that option.

**Switching back to an older Stable** can reinstall the unsigned FFmpeg runtime. A build
that predates the signed pin only recognizes its own runtime and downloads that version on
Install / Repair. Return to a signed build to upgrade the old managed copy.

Each stable ships the same three installer variants as Nightly. Manifest installer URLs point at
the versioned release (`/releases/download/v<version>/...`), not at `/releases/latest/download/`
for the binaries, so a cached manifest cannot fetch a newer release's differently named setup.

### Stable hotfixes

Use this path when the user asks to publish a targeted fix for the current Stable
line. The regular Stable runbook below promotes all of develop. A hotfix leaves
unreleased features on develop and uses the existing Stable Release workflow.
Preparing a proposal or merging a fix alone does not authorize a release tag.

1. **Establish the baseline.** Fetch remote main and develop. Read both public
   updater manifests and check the latest non-prerelease tag against the Stable
   version. Verify that tag is an ancestor of main. Review the full diff from
   that tag to main, including previously merged fixes. If main has unrelated
   changes, stop and agree on a release base before proceeding. Never reset main
   or silently include other work.
2. **Isolate the fix.** Branch from the verified main tip. Port only the fix
   and regression tests if they are missing. Test the original failure and
   recovery on the Stable code. If a fix needs to land early on develop, use a
   separate PR there and check for duplicate changes during the merge back.
3. **Prepare a patch.** Pick an unused patch on the Stable line. When both
   channels share a major and minor version, choose a patch above both feeds.
   Check published and pending version tags on both channels. A newer Nightly
   minor stays on its own line. Create the usual unticked release plan, update
   the three app version fields, and repeat the WebView2 review, tests and
   warning-denied Clippy checks in regular Stable steps 3–4. Keep the rolling
   Nightly release unchanged.
4. **Review against main.** Open the release PR into main. Check its scope
   against the published tag as well as the PR base. Address review findings
   and require green Ubuntu and Windows CI on the final revision. After merge,
   fetch main again. Verify the reviewed tree matches the release commit and
   recheck the baseline, public versions and tag availability. If the base
   moved unexpectedly, review the new diff before tagging.
5. **Publish from main.** Follow regular Stable steps 6–8 below using the exact
   verified remote main commit. The same immutable tag, unsigned input review,
   Dain's signing approval, ten assets and public download checks apply.
   Verify all three installer manifests. For a setup or updater blocker, provide
   the manual installer link to affected users after verification.
6. **Restore ancestry.** From current develop, merge the released main commit
   on a reconciliation branch. Resolve version conflicts in Cargo, Cargo.lock
   and Tauri together. Retain development features, compatible dependency pins
   and the newer reviewed runtime. Record the release and verification in
   `handoff.md`. Review the resulting diff and merge the PR into develop after
   CI with a **merge commit** so the main parent survives. If the fix already
   exists, a history-only merge can still be necessary. Fetch both refs and
   verify `git merge-base --is-ancestor origin/main origin/develop` succeeds.
   Keep any later main changes under separate review.

For a transient failure, retry the same workflow. If a tagged input must change,
use a new patch and immutable tag. Build and publish through Actions only.

### Agent runbook: “make a new Stable release”

When the user asks for a new Stable, carry out this entire sequence:

1. Confirm the intended commit is on `develop` with green Ubuntu and Windows CI, then fast-forward
   `main` so the two branches are identical.
2. Read the current `/releases/latest/download/latest.json` (404 on the first Stable is expected),
   choose the next patch version, and create the usual unticked release plan.
3. Update `apps/clipline-app/Cargo.toml`, the `clipline-app` entry in `Cargo.lock`, and
   `apps/clipline-app/tauri.conf.json` to that exact version. Re-review WebView2 Fixed Version
   metadata as for Nightly.
4. Run `scripts/verify-webview2-runtime.ps1`, `cargo test --workspace`, and
   `cargo clippy --workspace --all-targets -- -D warnings`.
5. Commit and push release metadata on a branch, merge its PR into `develop` after Ubuntu and
   Windows CI passes, then fast-forward `main` again. Do not tag a commit that is not yet
   contained in remote `main`.
6. Create and push the immutable `v<version>` tag at that exact `main` commit.
7. Watch the **Stable Release** GitHub Action, review the unsigned inputs, and have Dain approve its
   `release-signing` environment gate. Do not upload assets while the action is running.
8. Confirm `gh release view v<version>` is a published non-prerelease targeting the release commit,
   is GitHub's latest release, and exposes exactly ten assets. Confirm
   `/releases/latest/download/latest.json` and `latest-electron.json` match the staged manifests.
9. Record the published commit, release URL, version, and verification result in `handoff.md`.

For a transient Actions failure, rerun the same tag workflow. If the release inputs or code need a
new commit, bump to the next patch version and create a new tag; never force-move an existing
`v<version>` tag.

Stable publication is automatic from the version tag. After the release commit is on `main`:

```powershell
git switch main
git pull --ff-only origin main
$version = (Get-Content apps/clipline-app/tauri.conf.json -Raw | ConvertFrom-Json).version
git tag "v$version"
git push origin "v$version"
```

`.github/workflows/stable.yml` rejects tags whose version does not exactly match Cargo, Cargo.lock,
and Tauri, tags outside `main`, and version regressions against the current GitHub latest
non-prerelease. It builds the same ten assets as Nightly (baking the Stable update-channel
default via `CLIPLINE_DEFAULT_UPDATE_CHANNEL=stable`), uploads them to a draft GitHub release
for `v<version>`, then publishes that release as latest. It does not move or delete previous Stable
releases. `docs/release.workflow.yml` remains the future SignPath Authenticode template and is not
the active Stable pipeline.
