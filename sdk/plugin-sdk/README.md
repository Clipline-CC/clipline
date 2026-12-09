# `@clipline/plugin-sdk`

Zero-build TypeScript definitions (`index.d.ts`) for authoring synchronous Clipline game-tracker plugins tested with `clipline-plugin-test` and loaded via **Settings -> Games -> Developer Mode**.

## Package layout

A local plugin folder contains:

```text
my-cs2-tracker/
  clipline-plugin.json
  transform.js
  assets/
    icon.png          # optional PNG or WebP (<= 512 KiB, 1..=1024 px)
```

## Volunteer quickstart manifest (`clipline-plugin.json`)

Choose a distinct plugin `id`. Clipline reserves `cs2`, `league_of_legends`, `valorant`, and `osu`. For `"telemetry_source": "cs2_gsi"`, set `"game_key": "cs2"` and include `"cs2.exe"` in `executable_names`. Clipline adds the CS2 Setup tab and clamps CS2 plugins to replay recording. Local plugins can declare non-privileged `config.*` controls and HTTPS help links.

```json clipline-plugin.json
{
  "schema_version": 1,
  "id": "my_cs2_tracker",
  "version": "0.1.0",
  "game_key": "cs2",
  "game_name": "Counter-Strike 2",
  "summary": "Custom Counter-Strike 2 highlight tracker.",
  "default_enabled": false,
  "recording_mode": "replays_only",
  "executable_names": ["cs2.exe"],
  "telemetry_source": "cs2_gsi",
  "entry": "transform.js",
  "remote_image_origins": [],
  "assets": {
    "icon": "assets/icon.png"
  },
  "presentation": {
    "event_rail": {
      "enabled": true,
      "title": "Match events"
    },
    "search_facets": [
      {
        "key": "map",
        "prefixes": ["map"],
        "chip_label": "Map",
        "hint": "Mirage, Inferno, Dust II"
      }
    ],
    "settings_tabs": [
      {
        "id": "options",
        "label": "Options",
        "controls": [
          {
            "type": "toggle",
            "id": "track_aces",
            "binding": "config.track_aces",
            "label": "Highlight ace rounds",
            "default_value": true
          }
        ]
      }
    ]
  }
}
```

Set the optional `min_clipline_version` to the first Clipline release that supports the features your plugin needs. Use strict `MAJOR.MINOR.PATCH` with no prefix, prerelease, or build suffix. Clipline checks the requirement during loading and GitHub staging. Builds that predate this check ignore unknown manifest fields.

## Minimal `transform.js`

Use JSDoc `@type` hints with `index.d.ts` for editor autocomplete without any bundler:

```js
/// <reference path="../sdk/plugin-sdk/index.d.ts" />

/** @type {import("@clipline/plugin-sdk").CreatePluginFn<{ kills: number }, any>} */
function createPlugin(ctx) {
  "use strict";
  return {
    init(settings) {
      console.log("loaded", ctx.pluginId, JSON.stringify(settings));
      return { kills: 0 };
    },
    step(prevState, payload, meta) {
      const next = { kills: prevState.kills || 0 };
      const outputs = [];
      const k = payload?.player?.match_stats?.kills;
      if (typeof k === "number" && k > next.kills) {
        next.kills = k;
        outputs.push(
          { op: "define_kind", id: "kill", category: "kill", label: "Kill", glyph: "crosshair" },
          { op: "upsert_marker", id: `kill-${k}`, kind: "kill", importance: 2, involves_local_player: true },
        );
      }
      return { state: next, outputs };
    },
  };
}
```

## Refining markers and using images

`upsert_marker` requires `id` and `kind` on every call. An explicit `t_recording_s` selects the owning match by recording time. Omit it or pass `null` to refine the most recent retained marker with that ID, even after a new match starts. With an omitted or `null` timestamp and no retained marker, Clipline inserts at the observation time.

- Omitted `FieldUpdate` values such as `actor`, `target`, `image_key`, and `target_image_key` preserve the previous value. Pass `null` to clear or a value to replace.
- For `importance`, `involves_local_player`, and `estimated`, omission and `null` both preserve the previous value. On insert they default to `0`, `false`, and `false`. Set `estimated: true` when the marker is inferred and refine it when confirmed.
- `upsert_interval` requires `title`. `update_snapshot.match_id` sets a producer-defined match identifier for the clip sidecar. Omit it to preserve the current ID or pass `null` to clear it. Clipline also stamps the clip's `recording_start_unix_ms`. Trimming in Clipline 1.0.16 and earlier drops fields those readers do not recognize.

Use `define_image` to share a single image reference across markers. Clipline accepts a declared local asset such as `asset:assets/icon.png` or an HTTPS URL whose origin is in `remote_image_origins`. Assign the definition's ID to `image_key` for the actor portrait or, when there is no actor, the event icon. Use `target_image_key` for the target portrait and `define_kind.icon_ref` for a kind-level icon such as a weapon.

```js
outputs.push(
  { op: "define_image", id: "local", image_ref: "asset:assets/icon.png" },
  { op: "upsert_marker", id: "kill-42", kind: "kill", actor: "Local player", image_key: "local" },
);
```

Clipline keeps up to 128 image IDs per recording and allows redefining an existing ID. The clip sidecar's `images` dictionary carries the definitions referenced by its retained markers. Review falls back to the marker glyph or text when artwork is unavailable.

## Capturing an auth-stripped `.jsonl` fixture

Never commit live Valve GSI bearer tokens to fixture files. When capturing local GSI POST bodies to a `.jsonl` file, strip the top-level `"auth"` object from every JSON line before saving or sharing:

```powershell
# Strip "auth" from each line of a raw GSI capture into a shareable .jsonl fixture:
Get-Content raw-gsi.jsonl | ForEach-Object {
  $obj = $_ | ConvertFrom-Json
  $obj.PSObject.Properties.Remove('auth')
  $obj | ConvertTo-Json -Compress -Depth 20
} | Set-Content -Encoding utf8 capture-stripped.jsonl
```

Each line in the `.jsonl` file is a raw telemetry JSON object (optionally carrying `ts_ms`, `obs_recording_s`, or `now_unix_ms`; if omitted, `clipline-plugin-test` assigns a deterministic synthetic clock).

## Testing locally with `clipline-plugin-test`

```powershell
# Human summary + sidecar byte budget + init/step console logs:
cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- path/to/my-cs2-tracker capture-stripped.jsonl

# Deterministic PluginDataV1 JSON + respawn-continuity check every 5 events:
cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- path/to/my-cs2-tracker capture-stripped.jsonl --json --respawn-every 5

# Golden diff check + custom plugin config settings:
cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- path/to/my-cs2-tracker capture-stripped.jsonl --settings '{"track_aces":true}' --golden expected.json
```

## Loading in Clipline Developer Mode

1. Open **Settings -> Games** and enable **Developer Mode**.
2. Click **Choose plugin folder...** and select your plugin directory.
3. Review the permission summary and click **Approve & activate**.
4. Enable your local tracker in **Supported Games** (all local plugins start disabled by default) and use **Reload** + the **Worker Logs** panel to iterate.
