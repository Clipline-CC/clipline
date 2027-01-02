# VALORANT match detection

**Goal:** record VALORANT matches automatically, without the menus.

League starts a separate game process per match. VALORANT uses one window for menus, agent select and matches, so window detection alone can't tell them apart.

**Source:** `%LOCALAPPDATA%\VALORANT\Saved\Logs\ShooterGame.log`. The game writes its state as it changes:

`LogGameFlowStateManager: [PlatformTime: 111.326565] Broadcasting state changed to InGame`

States: `Initialization`, `MainMenu`, `Pregame`, `InGame`, `WatchingReplay`, `PlatformFaulted`, `Invalid`, and a `TransitionTo…` for most of them.

**Not used:** OCR needs constant scanning. The Riot Client's local API needs the login token from its lockfile and is undocumented.

## Rules

- `InGame` starts a match. `TransitionToInGame` changes nothing, so a reload in a match doesn't split it. Every other state ends it.
- Only complete lines count, and only text added since the last look is read.
- The log belongs to the running game only if it was written after that process started. After a crash the old one still says `InGame`.
- With no readable state for 3 minutes, VALORANT counts as in a match. Recording too much beats silently missing matches if Riot changes the log.
- Outside a match, VALORANT's window is hidden from all detection, so a custom rule can't pick up the menus. With the built-in game turned off, custom rules work as before.

## Steps

- [ ] `valorant_match.rs`: log reader with tests on real log lines.
- [ ] Built-in `valorant` profile.
- [ ] Filter in `games::detect_active_game`.
- [ ] Check against the running game: match found, recording starts, recording ends on leaving.
- [ ] Workspace tests, clippy, `handoff.md`, `docs/COMPATIBILITY.md`.
