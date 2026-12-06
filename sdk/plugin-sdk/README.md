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

Local plugins use a distinct non-reserved `id` (never `cs2`, `league_of_legends`, `valorant`, or `osu`), set `"game_key": "cs2"` when using `"telemetry_source": "cs2_gsi"`, and may only declare non-privileged `config.*` controls and `https://` `help_link`s (the host automatically injects CS2 Setup UI when overriding `cs2.exe`):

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

# Validate a bundled first-party plugin seed (e.g. bundled CS2):
cargo run -p clipline-plugin-runtime --bin clipline-plugin-test -- apps/clipline-app/plugin-seeds/cs2 crates/clipline-plugin-runtime/tests/fixtures/cs2/casual-round.jsonl --bundled --respawn-every 5
```

## Loading in Clipline Developer Mode

1. Open **Settings -> Games** and enable **Developer Mode**.
2. If overriding `cs2.exe`, enable **Override bundled CS2 tracker**.
3. Click **Choose plugin folder...** and select your plugin directory.
4. Review the permission summary and click **Approve & activate**.
5. Enable your local tracker in **Supported Games** (all local plugins start disabled by default) and use **Reload** + the **Worker Logs** panel to iterate.
