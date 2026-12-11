# Authenticode signing for Clipline and its FFmpeg runtime

Base: `develop` at `8f4ad911` (1.0.18).

## Why

Smart App Control (and WDAC policies) refuse unsigned binaries. Two users
have hit `0xC0E90002` (`STATUS_SYSTEM_INTEGRITY_POLICY_VIOLATION`) on the
unsigned BtbN FFmpeg DLLs (`avfilter-11.dll`, `avformat-62.dll`). PR #285 made
Clipline explain the block, but the fix is a trusted signature on every PE file
we ship or download: the app, the plugin worker sidecar, the NSIS installer and
uninstaller, and the eight FFmpeg executables/DLLs.

## What already exists

- Azure Artifact Signing account `clipline` (East US,
  `https://eus.codesigning.azure.net/`), Public Trust certificate profile
  `Clipline`. Subject: `CN=Dain Im, O=Dain Im, L=Fort Lee, S=nj, C=US`.
- Entra app `clipline-signing` with one federated credential for GitHub OIDC.
  Subject is the immutable-ID form
  `repo:Clipline-CC@318008469/clipline@1265421354:environment:release-signing`
  (the plain `repo:Clipline-CC/clipline:…` form fails with AADSTS700213). It
  has the Certificate Profile Signer role on `Clipline` and no secrets.
- `release-signing` environment variables: `AZURE_TENANT_ID`,
  `AZURE_CLIENT_ID`, `AZURE_SUBSCRIPTION_ID`, `ARTIFACT_SIGNING_ENDPOINT`,
  `ARTIFACT_SIGNING_ACCOUNT`, `ARTIFACT_SIGNING_PROFILE`. The environment
  requires Dain's approval and admits only `nightly-v*` and `v*` tags.
- Smoke test passed (run 48730818494): `azure/login@v3.1.0` (OIDC) and
  `azure/artifact-signing-action@v2.0.0` signed `avformat-62.dll`; the
  signature is `Valid`, chains to Microsoft Identity Verification Root CA 2020,
  is RSA-timestamped by `timestamp.acs.microsoft.com`, and `signtool verify /pa`
  passes. The workflow, tags, branch, and temporary tag rule were removed.

## Constraints that shape the design

- Authenticode must be applied **before** NSIS packs the app exe, the sidecar
  and the uninstaller, so it has to run inside Tauri bundling
  (`bundle.windows.signCommand`), not afterwards on the finished installer.
- Today the build job is unprivileged (`tauri.unsigned.conf.json`) and only
  `_sign-release.yml` (protected `release-signing`) holds keys. Keep that
  property: compiling dependency code must not run with signing access.
- Tauri updater signatures (`.sig`) cover the final installer bytes, so they
  must be produced after Authenticode. `prepare-nightly-assets.ps1` builds the
  updater manifests from installer bytes, so it has to move after Authenticode too.
- The managed FFmpeg verifier pins every file's SHA-256, `manifest_sha256` and
  `archive_url` in `PROVENANCE.json`. Re-signed files have new hashes, so the
  manifest must change. Every existing install then fails verification and
  shows Install/Repair (it is never "blocked", because a block is only detected
  on a tree that has already passed verification).
- FFmpeg stays a separate LGPL process and its files remain user-replaceable
  through `CLIPLINE_FFMPEG`. Re-signing doesn't modify the library code. When
  we redistribute the files we must also host the matching source.

## Decisions (confirmed by Dain 2026-12-11)

1. **Split build from bundle.** The unprivileged job runs
   `cargo tauri build --no-bundle` and uploads the binaries plus staged
   resources. The protected job checks out the same SHA and runs
   `cargo tauri bundle` with a signing config, so only the pinned Tauri CLI,
   NSIS and the signer ever see the Azure token. If the spike (Task 1) shows
   `tauri bundle` can't reproduce the current installers, fall back to running
   the whole build job under `release-signing`.
2. **Signed FFmpeg lives in this repo** as a prerelease with `--latest=false`
   on an immutable `ffmpeg-runtime-<n>` tag. This needs a permanent
   `ffmpeg-runtime-*` tag rule on `release-signing`, and Dain still approves
   each run.
3. **Existing FFmpeg installs auto-repair.** If a previously installed managed
   tree no longer verifies only because it matches a superseded runtime,
   Clipline downloads the signed one in the background once per launch, using
   the existing install progress UI. If that fails, the user sees the normal
   Install button.

## Tasks

- [ ] **Task 1: bundle spike (throwaway branch, no signing).** On a Windows
  runner: `cargo tauri build --no-bundle` then `cargo tauri bundle` for regular
  and standalone with the plugin-host config. Diff the NSIS payloads (7-Zip
  extracts NSIS) against today's `cargo tauri build` output: same file set and
  same binaries. With a dummy `signCommand` that logs `%1`, record exactly
  which files Tauri 2.11.2 passes to it. It must include `clipline-app.exe`, the
  `clipline-plugin-host` sidecar, `uninstall.exe`, and the setup exe. Check
  whether it also passes resources: Microsoft-signed WebView2 files must not
  be re-signed, and FFmpeg resources will already be signed. Record findings
  here before Task 3.
- [ ] **Task 2: one signing entry point.** `scripts/sign-authenticode.ps1 -Path <file>`:
  pinned `signtool` plus the Artifact Signing dlib client (exact NuGet version
  and SHA-256 pinned, like `install-pinned-tauri-cli.ps1`). It writes
  `metadata.json` from the environment variables, authenticates with the Azure
  CLI credential left by `azure/login`, uses SHA-256 file digest and RFC 3161
  timestamping, then verifies the file: `Get-AuthenticodeSignature` is `Valid`,
  the signer subject equals the expected subject, and a timestamp is present.
  Without a successful verification it fails. Tauri's `signCommand` and the
  FFmpeg workflow both call this script, so there's a single signing path.
  Failing contract test first in `repository_security.rs`: the script pins the
  dlib hash, timestamps, and verifies the expected subject.
- [ ] **Task 3: release pipeline.** Contract tests first in
  `repository_security.rs` and `scripts/tests/test-release-signing.ps1`:
  - Build jobs never reference `release-signing`, `id-token: write`, or Azure.
  - Only `_sign-release.yml` holds `id-token: write`, pins
    `azure/login` by SHA, and runs `tauri bundle` with the signing config.
  - Updater signatures come after Authenticode.
  - Nightly and Stable both still publish exactly seven assets.

  Then implement:
  - Build job: `--no-bundle`, upload binaries plus staged FFmpeg/WebView2/sidecar
    inputs as the unsigned artifact.
  - Sign job: checkout, download, `azure/login`, bundle both variants with
    `tauri.signed.conf.json` (`signCommand` → Task 2 script), verify the
    Authenticode signature on both installers and on each extracted payload PE.
    Then run `prepare-nightly-assets.ps1` (moved here), the Tauri updater
    signatures, and upload. Publish stays unchanged.
- [ ] **Task 4: signed FFmpeg runtime workflow.**
  `.github/workflows/ffmpeg-runtime.yml`, which runs on `ffmpeg-runtime-*`
  tags in `release-signing`:
  1. Read the `upstream` block (Task 5), download the BtbN archive, and verify
     its archive hash and each allowlisted file's hash.
  2. Sign the eight PE files with the Task 2 script.
  3. Repack a zip with the same `archive_root` layout containing only the
     allowlisted files.
  4. Fetch the FFmpeg source tarball for the pinned commit and the
     FFmpeg-Builds revision used.
  5. Publish a prerelease (`--latest=false`) with the zip, the source,
     `SHA256SUMS`, and a job summary holding the new manifest fragment.
  6. Re-download from the public URL and re-verify, as the release workflows
     already do.
- [ ] **Task 5: manifest switch.**
  - Failing tests first:
    - `FfmpegRuntimeManifest` gains an optional `upstream` audit block (BtbN
      archive URL/SHA-256/size, per-file upstream hashes) and a `supersedes`
      list of prior `release_tag`/`manifest_sha256` pairs.
    - Parsing stays schema 1 and unknown-field tolerant.
    - The `ffmpeg_release_staging_is_pinned_allowlisted_and_attributed`
      contract follows the new provider.
  - `verify-ffmpeg-resource.ps1` additionally requires every staged PE to carry
    a `Valid` signature with the expected subject (Windows), so a standalone
    build can't ship unsigned FFmpeg.
  - Repoint `provider`, `release_tag`, `archive_*`, and `source_offer_url` to
    the Task 4 release and update the file hashes.
- [ ] **Task 6: existing installs auto-repair.** Failing tests first, neutral:
  - A managed tree whose `PROVENANCE.json` matches a `supersedes` entry
    classifies as `SupersededManaged`.
  - Startup schedules exactly one background ensure for it.
  - Ensure still refuses while blocked.
  - A failed auto-repair degrades to the normal Install affordance without
    retry loops.

  Then wire it into `app/setup.rs` using the existing install controller and
  progress events. UI contract test: the FFmpeg row shows "Updating FFmpeg"
  during an auto-repair, and its `[hidden]` rules stay explicit.
- [ ] **Task 7: docs.** `docs/release-updates.md`: the approval gate now
  covers Authenticode and updater signing, how to cut an `ffmpeg-runtime-*`
  release, and what to do if Azure validation lapses. Also record the
  immutable-ID OIDC subject, `ddoc.md` (distribution/security), and
  `handoff.md`.
- [ ] **Task 8: acceptance on Smart App Control.**
  1. Fresh Windows 11 VM with SAC **On** (a clean install starts in
     Evaluation; switch it to On).
  2. Install the signed regular Nightly, install FFmpeg, and check that posters,
     Copy Clip export, and an FFmpeg-encoder recording work with no Bad Image
     dialog and no CodeIntegrity 3077/3033 events.
  3. Repeat with the standalone installer.
  4. Upgrade from 1.0.18 with the old unsigned FFmpeg installed and check that
     auto-repair replaces it.
  5. Ask the two reporting users to confirm on their machines.

## Commits

- `docs(plan): sign Clipline and its FFmpeg runtime with Artifact Signing`
- `build(release): add one pinned Authenticode signing script`
- `ci(release): bundle and sign installers in the protected job`
- `ci(ffmpeg): publish a re-signed LGPL FFmpeg runtime`
- `feat(ffmpeg): pin the signed runtime and record its upstream`
- `feat(ffmpeg): auto-repair a superseded managed runtime`
- `docs: record Authenticode signing in release docs, ddoc and handoff`

## Out of scope

- SmartScreen reputation. A signature lets it build over time; there's
  nothing more to do here.
- Kernel/driver signing, MSIX, and signing for any OS other than Windows.
