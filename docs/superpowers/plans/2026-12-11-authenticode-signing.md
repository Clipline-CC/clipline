# Authenticode signing for Clipline and its FFmpeg runtime

Base: `develop` at `8f4ad911` (1.0.18). Revised after independent reviews
by GPT-6.2 Astra and Claude Fable 5.2; their findings are folded in below.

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

## Facts the design depends on

Checked against the code and the `tauri-cli-v2.11.2` / `tauri-bundler` source.

- **Authenticode happens inside Tauri bundling.** NSIS packs the app exe, the
  sidecar and NSIS plugin DLLs, and generates `uninstall.exe` at install time
  through `!uninstfinalize`. Only `bundle.windows.signCommand` can sign all of
  these (`nsis/mod.rs:300-305`).
- **Tauri signs every unsigned `.exe`/`.dll` resource in place**
  (`nsis/mod.rs:791-792`, `sign.rs:266-284`) and skips files that are already
  signed. That's fine for the Microsoft-signed WebView2 runtime, but unsigned
  FFmpeg resources would get new bytes that no longer match
  `ffmpeg-runtime.json`. `beforeBundleCommand` (`verify-ffmpeg-resource.ps1`)
  runs before that signing (`tauri-cli bundle.rs:189-199`), so it wouldn't catch it.
  **So the signed FFmpeg runtime must exist and be pinned before the release
  pipeline signs anything** (Tasks 2–3 come before Task 4).
- **Regular and standalone are different executables.** The WebView2 install
  mode is compiled in (`src/app/commands.rs:126-129`) and picks the updater
  endpoint (`src/app/updates.rs:33`). Both variants need their own
  `--no-bundle` build, and both builds write the same
  `target/release/clipline-app.exe` and NSIS output path.
- **`tauri bundle` signs updater artifacts itself** whenever
  `createUpdaterArtifacts` is on (`tauri.conf.json:48`) and the key is
  present. The signing config must turn it off, so the updater key stays in
  its own step.
- **`prepare-nightly-assets.ps1` needs the `.sig` files first**
  (`:66-73`, `:102-104`). The order is: Authenticode → Tauri updater `signer
  sign` → `prepare-nightly-assets.ps1` without `-Unsigned`.
- **A reusable workflow can't exceed its caller's permissions.** The callers
  are `contents: read`, so their `sign:` job must grant `id-token: write`.
- **Managed FFmpeg in the wild is a single known tree.** Every on-demand
  install since `0e61a731` has `release_tag` `autobuild-2026-06-30-13-34`, the
  same eight file hashes, and the same `manifest_sha256` (the manifest is
  byte-identical from `0e61a731` to `8f4ad911`). Older manifests were only ever
  bundled, never downloaded.
- **Ensure refuses whenever any discovered candidate is blocked**
  (`src/ffmpeg_install.rs:174-175`, `status.rs:74-75`), not only the managed
  tree. A blocked `CLIPLINE_FFMPEG` or PATH binary would therefore also stop a
  managed repair.
- **Publishing a managed tree is an atomic rename** (`verify.rs:183-204`), so
  there are no half-installed trees. The rename can still fail while an FFmpeg
  child holds the DLLs open.

## Decisions (confirmed by Dain 2026-12-11)

1. **Split build from bundle.** The unprivileged job compiles both variants
   with `--no-bundle`. The protected job checks out the same SHA and runs
   `cargo tauri bundle` with a signing config. This widens the protected job's
   trust boundary from "pinned signer only" to the pinned Tauri CLI, NSIS, the
   signing script and the repo's bundle config at the tagged commit. It's still
   no dependency build scripts and no compiler. The Azure login is held only for
   the bundling steps. If the spike (Task 1) shows `tauri bundle` can't
   reproduce today's installers, fall back to building under `release-signing`.
2. **Signed FFmpeg lives in this repo** as a prerelease with `--latest=false`
   on immutable `ffmpeg-runtime-<n>` tags. That needs a permanent
   `ffmpeg-runtime-*` tag rule on `release-signing` and a tag ruleset limiting
   who can create such tags. Dain approves each run, and the release is never deleted.
3. **Existing FFmpeg installs are replaced in the background.** Until then the
   superseded tree keeps working, so users without Smart App Control lose
   nothing while the download runs.

## Tasks

- [ ] **Task 1: bundle spike (throwaway branch, dummy signer, no Azure).**
  On a Windows runner, check each of these and record the result here before
  Task 3:
  - Build regular and standalone each with `--no-bundle`. Stash each exe under
    a variant name, swap it back into `target/release/`, and run
    `cargo tauri bundle` for it.
  - 7-Zip-extract both installers and diff them against today's
    `cargo tauri build` output: same file set and same binaries.
  - With a dummy `signCommand` (object form `{cmd, args}`, with `%1` as its
    own argument and paths relative to `apps/clipline-app`, no single quotes),
    log every file Tauri passes to it. Expect `clipline-app.exe`, the sidecar,
    the NSIS plugin DLLs, the uninstaller and the setup exe. Expect resources
    only when they're unsigned.
  - Silent-install each installer and confirm `uninstall.exe` went through the
    dummy signer.
  - Confirm `createUpdaterArtifacts: false` stops Tauri asking for the updater
    key.
  - Measure how long one bundle takes, then check that an OIDC `az` session
    still issues Artifact Signing tokens after that long. If it doesn't,
    re-login between variants.

  **Findings (2026-12-11, runs 48733208624 and 48736473567).** The split works.
  - **Payloads match.** Split and today's installers have the same file set
    (regular 9, standalone 278) with identical bytes, except for the
    `clipline-app.exe` link stamp.
  - **The exe difference is only a relink.** Two identical `--no-bundle` builds
    differed in 24 bytes from offset 272: the PE `TimeDateStamp` and the CodeView
    debug record, written whenever the linker reruns. `tauri bundle` and a full
    `tauri build` leave the exe byte-identical (0 differing bytes). Neither
    patches the bundle-type marker; it stays `__TAURI_BUNDLE_TYPE_VAR_UNK`,
    as today. Consequence: the exe isn't reproducible across links, so release
    checks must compare against the build artifact's exe, never a rebuild.
  - **Files passed to `signCommand`, per variant, in order:**
    1. the sidecar (`clipline-plugin-host-x86_64-pc-windows-msvc.exe`)
    2. `clipline-app.exe`
    3. every unsigned PE resource (all eight FFmpeg files in standalone)
    4. the NSIS plugins `NSISdl.dll`, `StartMenu.dll`, `System.dll`,
       `nsDialogs.dll` and `nsis_tauri_utils.dll`
    5. the uninstaller, as `nstXXXX.tmp` from `!uninstfinalize`
    6. the setup exe

    The 7-Zip extract also shows `nsExec.dll` under `$PLUGINSDIR` in standalone,
    and that DLL was not passed. The post-sign check must flag any unsigned
    payload PE so it gets resolved in Task 4. Microsoft-signed WebView2 files are
    skipped.
  - **The uninstaller is covered.** Silent installs put an `uninstall.exe`
    byte-identical to the logged `nstXXXX.tmp`, and the installed app and
    sidecar match their logged hashes too.
  - **The `signCommand` path must be absolute.** The uninstaller call runs with
    cwd `target\release\nsis\x64`; every other call runs from
    `apps/clipline-app`. Absolute forward-slash paths in the `{cmd, args}`
    form worked everywhere, so the workflow writes `tauri.signed.conf.json` at
    runtime with absolute paths.
  - **`createUpdaterArtifacts` must be off.** With it on and no key, `tauri
    bundle` fails at the end ("A public key has been found, but no private key").
  - **Timing.** The regular bundle takes 15 s, the standalone bundle 395 s
    (LZMA over a 385 MB installer). Its first and last signatures are about 6½
    minutes apart. The OIDC lifetime wasn't tested (no Azure in the spike), so
    Task 4 runs `azure/login` immediately before each variant's bundle.
- [ ] **Task 2: one signing entry point.** `scripts/sign-authenticode.ps1 -Path <file>`:
  - Pinned `signtool`, plus the Artifact Signing dlib client. Pin the exact
    NuGet version and SHA-256, as `install-pinned-tauri-cli.ps1` does.
  - Writes `metadata.json` from the environment variables and authenticates
    with the Azure CLI credential.
  - Uses a SHA-256 digest and RFC 3161 timestamping.
  - Then verifies the file: `Get-AuthenticodeSignature` is `Valid`, the
    subject is exact, and a timestamp is present. If any check fails, the
    script fails.

  Tauri's `signCommand` and the FFmpeg workflow both call this script.
  Failing contract test first in `repository_security.rs`: the dlib is
  hash-pinned, signing is timestamped, and the expected subject is checked.
- [ ] **Task 3: signed FFmpeg runtime.** These are separate commits, run in
  this order:
  1. **Upstream record.** A separate file,
     `apps/clipline-app/ffmpeg-upstream.json`, rather than a block inside
     `ffmpeg-runtime.json`. Every managed install's `PROVENANCE.json` pins the
     manifest's SHA-256, so any byte change to `ffmpeg-runtime.json` makes every
     existing install fail verification and ask to re-download identical files.
     The manifest must change only once, at the switch (step 4).

     The file records the BtbN release, the archive URL/SHA-256/size/root, the
     version line, the configuration lists, and the per-file hashes. It also
     records the full FFmpeg-Builds commit the autobuild tag points at
     (`7a83528e…`) and the full FFmpeg commit (`ce3c09c1…`).

     Failing contract test first: the record is a BtbN LGPL build with
     40-hex revisions. While the manifest still names BtbN, every shared field
     and file must equal the manifest. Runtime behaviour is unchanged. The
     `supersedes` list moves to step 4, since it only means something once the
     manifest changes.
  2. **Workflow** `.github/workflows/ffmpeg-runtime.yml`, triggered by
     `ffmpeg-runtime-*` tags. The tagged commit must be contained in `develop`
     (the same ancestry check the release workflows use).
     - The `sign` job (in `release-signing`, `id-token: write`):
       1. Verify the BtbN archive and each file against `ffmpeg-upstream.json`.
       2. Log in, sign the eight PE files with the Task 2 script, then log out.
       3. Repack the zip with the same `archive_root` layout, containing only
          the allowlisted files plus `LICENSE.txt` and a "re-signed, otherwise
          unmodified" notice.
       4. Collect the LGPL sources:
          - the FFmpeg source tarball for the pinned commit
          - a mirrored snapshot of the FFmpeg-Builds revision
          - the sources, or exact pinned upstream URLs, of the third-party
            libraries statically linked into the DLLs (the build is LGPLv3 via
            `--enable-version3`)
     - The `publish` job (`contents: write`, no Azure access):
       1. Create the prerelease with `--latest=false`, containing the zip, the
          sources and `SHA256SUMS`.
       2. Re-download from the public URLs and re-verify.
       3. Print the new manifest fragment in the job summary.
     - Contract test: the workflow includes the ancestry check, publishes a
       prerelease with `--latest=false`, splits the jobs, and never deletes the
       release.
  3. **Tag rules.** Dain adds the environment tag rule and the tag ruleset.
     Then: tag `ffmpeg-runtime-1` → approve → run.
  4. **Pin commit.** Point `provider`, `release_tag`, `archive_*` and
     `source_offer_url` at the release, and update the file hashes. Failing
     tests first: `FfmpegRuntimeManifest` gains a `supersedes` list, still
     schema 1 and unknown-field tolerant. Each entry holds a `release_tag`, a
     `manifest_sha256` and per-file hashes, seeded with the single in-the-wild
     tree. Task 5 uses it. Also update:
     - the BtbN-specific assertions at `repository_security.rs:598-601`
     - `THIRD-PARTY-NOTICES.md` and `ffmpeg/README.md` (the contract tests
       assert both)
     - `verify-ffmpeg-resource.ps1`, which also requires every staged PE to be
       `Valid` with the expected subject

  Open licensing question for Dain: LGPLv3 asks for "Installation
  Information" when a product refuses modified libraries. The managed verifier
  does refuse them, and `CLIPLINE_FFMPEG` is the escape hatch. Document that
  hatch in the notice.
- [ ] **Task 4: release pipeline (after Task 3 ships).**
  - Rewrite these contract tests first, on purpose:
    - `repository_security.rs:209-250`. The signer may now check out the
      tagged SHA (with `persist-credentials: false`) and run `cargo tauri bundle`.
      It still never runs `cargo tauri build` or `cargo install`, and the build
      half before `\n  sign:` never references `release-signing`,
      `id-token`, Azure or `TAURI_SIGNING_*`.
    - The `:252-300` pin comments, with `azure/login` pinned by SHA plus
      `# v3.1.0`.
    - The `:1050` benchmark "identical release work" contract.
    - `scripts/tests/test-release-signing.ps1`, which today expects exactly
      two `run:` blocks.
  - **Build job:**
    - Compile regular and standalone with `--no-bundle`.
    - Upload as the unsigned artifact:
      - both exes under variant names
      - the staged sidecar
      - the staged FFmpeg and WebView2 resources
      - the generated release notes file
  - **Sign job,** in order:
    1. Check out the tagged SHA and download the artifact.
    2. Run `verify-webview2-runtime.ps1` and `verify-ffmpeg-resource.ps1`
       before logging in.
    3. Write `tauri.signed.conf.json` with absolute paths (`signCommand` →
       Task 2, `createUpdaterArtifacts: false`).
    4. For each variant: swap its exe in, run `azure/login`, then run
       `cargo tauri bundle` with `tauri.signed.conf.json`.
    5. `az logout`.
    6. Verify the Authenticode signature on both installers and on every
       extracted payload PE.
    7. Re-hash the extracted FFmpeg payload against `ffmpeg-runtime.json`
       (`verify-ffmpeg-resource.ps1 -ResourceDirectory`), so Tauri can't
       silently re-sign it.
    8. Assert each installer carries the right variant.
    9. Tauri updater `signer sign`, in its own step, with the key scoped to
       that step.
    10. Run `prepare-nightly-assets.ps1` without `-Unsigned`, then upload. It
        must still produce seven assets.
  - **New unprivileged `verify-install` job** (before publish): silent-install
    both installers, then check that `uninstall.exe`, the app and the sidecar
    have valid signatures with the expected subject.
  - Publish is unchanged.
- [ ] **Task 5: replace superseded FFmpeg installs.** Failing neutral tests
  first:
  - A managed tree that verifies against a `supersedes` entry classifies as
    `SupersededManaged`. It's still allowed to run, so posters and export keep
    working.
  - Startup schedules one background ensure, and only when the managed tree is
    the candidate discovery would actually use. An override, a PATH binary or
    the standalone bundle winning discovery means no download.
  - `RefuseBlocked` applies only when the block is on the **current** managed
    tree. A block on a superseded managed tree triggers replacement, because the
    new bytes are signed. Blocks on overrides or PATH binaries don't stop a
    managed replace.
  - Replacement waits while an FFmpeg child is running. If the rename still
    fails, it retries next launch, with at most 3 attempts per superseded
    `manifest_sha256` (persisted). After that the user sees the normal Install
    button with no download loop.

  Then wire it into `app/setup.rs` through the existing controller and
  progress events. UI contract test: the FFmpeg row shows "Updating FFmpeg"
  during replacement, and its `[hidden]` rules stay explicit.
- [ ] **Task 6: docs.**
  - `docs/release-updates.md`:
    - the approval gate now covers Authenticode and updater signing
    - how to cut an `ffmpeg-runtime-*` release
    - the immutable-ID OIDC subject, and what to do if Azure identity
      validation lapses
    - a channel-switching note: an older Stable that predates the signed
      runtime will reinstall the unsigned one
  - `ddoc.md` (distribution and security) and `handoff.md`.
- [ ] **Task 7: acceptance on Smart App Control.**
  1. Use a fresh Windows 11 VM with SAC **On** (a clean install starts in
     Evaluation; switch it to On).
  2. Install the signed regular Nightly and install FFmpeg. Posters, Copy Clip
     export and an FFmpeg-encoder recording must all work, with no Bad Image
     dialog and no CodeIntegrity 3077/3033 events.
  3. Repeat with the standalone installer.
  4. Upgrade from 1.0.18 with the old unsigned FFmpeg installed and confirm it
     keeps working until it's replaced.
  5. On a SAC VM where the old tree is blocked, confirm it's replaced rather
     than refused.
  6. Ask the two reporting users to confirm.

## Commits

- `docs(plan): sign Clipline and its FFmpeg runtime with Artifact Signing`
- `build(release): add one pinned Authenticode signing script`
- `feat(ffmpeg): record the upstream build Clipline re-signs`
- `ci(ffmpeg): publish a re-signed LGPL FFmpeg runtime`
- `feat(ffmpeg): pin the signed runtime`
- `ci(release): bundle and sign installers in the protected job`
- `feat(ffmpeg): replace a superseded managed runtime in the background`
- `docs: record Authenticode signing in release docs, ddoc and handoff`

## Out of scope

- SmartScreen reputation. A signature lets it build over time; there's
  nothing more to do here.
- Kernel/driver signing, MSIX, and signing for any OS other than Windows.
