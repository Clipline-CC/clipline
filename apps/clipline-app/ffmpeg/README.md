The standalone installer bundles the signed LGPLv3 runtime from
[ffmpeg-runtime-1](https://github.com/Clipline-CC/clipline/releases/tag/ffmpeg-runtime-1).
That release also includes FFmpeg source, build scripts and library source links.
Clipline adds Authenticode signatures to BtbN's executable and seven DLLs.

The actual binaries are ignored so they do not land in git. Use only
`scripts/stage-ffmpeg-resource.ps1`; it verifies the immutable archive and
copies the reviewed allowlist here with `PROVENANCE.json`, preserving:

- `ffmpeg.exe`
- FFmpeg DLL dependencies
- `LICENSE.txt` from the distribution and Clipline's third-party notice/source offer

`cargo tauri build --config tauri.standalone.conf.json` runs
`scripts/verify-ffmpeg-resource.ps1` before bundling and fails if this
directory is incomplete, differs from the manifest or provenance receipt,
or contains a binary without a valid timestamped Clipline signature.
The regular slim installer neither stages nor verifies this bundled resource.

## Building on a disconnected Windows host

Prepare the build image with your approved Windows trust updates before
disconnecting it. For `ffmpeg-runtime-1`, both the code signing and timestamp
chains lead to Microsoft Identity Verification Root Certificate Authority 2020.
The image needs that trusted root and any intermediate certificates and
revocation data required by its Windows policy. Matching hashes alone cannot
satisfy the signature check.

With networking disabled, run `scripts/verify-ffmpeg-resource.ps1` from the
repository root against the staged files. Confirm all eight signatures pass
before using the image to build installers. If trust validation fails, refresh
the image from your approved certificate sources and repeat the check.

## Using a modified build

FFmpeg remains a separate, independently replaceable process. Users may swap
these files for a compatible modified LGPL build and set `CLIPLINE_FFMPEG` to
its absolute executable path when launching Clipline without administrator rights.
Automatic discovery and elevated launches require the pinned executable/DLL hashes.
Bare PATH discovery is disabled on Windows.
