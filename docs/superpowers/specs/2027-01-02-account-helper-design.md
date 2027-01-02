# Account Helper for osu! and VALORANT

**Date:** 2027-01-02
**Status:** Proposed
**Related:** `2027-01-02-plugin-match-recording-design.md` (PRs #656 to #660)

## Goal

- osu!: one **Connect** button instead of registering your own API application.
- VALORANT: kill, death, assist, plant and defuse markers from Riot's official match API.

Both need a secret that can't ship inside Clipline. A small web service holds it.

## What each game needs

| | osu! | VALORANT |
|---|---|---|
| Sign-in | osu! OAuth | Riot Sign On (RSO) |
| Secret | Client secret | RSO client secret and a production API key |
| The helper does | Sign-in and token refresh | Sign-in, token refresh and fetching the match |
| Clipline fetches data | Directly from osu! | Through the helper |
| Can start | After registering one osu! application | After Riot approves a production key, then RSO |

## Sign-in

Sign-in uses no database and no sessions.

1. Clipline listens on a random `127.0.0.1` port, makes a random verifier, and opens `/connect/{provider}` with the port and the verifier's SHA-256 hash.
2. The helper redirects to the provider. `state` is encrypted and holds provider, port, hash and a five-minute expiry.
3. The provider returns to `/callback/{provider}`. The helper encrypts the authorization code together with the hash and expiry, and redirects to `http://127.0.0.1:{port}/`.
4. Clipline posts the encrypted code and its verifier to `/token/{provider}`. The helper checks them, exchanges the code and returns the tokens.

Why this shape:

- The result only reaches the computer whose browser signed in. Someone who sends a victim a sign-in link gets nothing, which a "start here, poll there" flow would not guarantee.
- No token appears in a URL or in browser history.
- The redirect host is fixed to `127.0.0.1`; only the port is variable.

`/refresh/{provider}` exchanges a refresh token and stores nothing.

## VALORANT matches

`POST /valorant/match` takes the player's RSO access token, the match ID and the region.

1. The helper asks Riot who the token belongs to. Clipline can't name a player itself.
2. It fetches the match with the production key and refuses if that player isn't in it.
3. It returns only what markers need: per round, the player's own kills, deaths and assists with their time in the round and the weapon, plants and defuses, the round winner, and the final score. Other players' names and IDs are left out, because they haven't opted in.

### Placing markers in the video

`gameStartMillis` can't be used. It is the "match found" time, and one report measured kills about 103 seconds early ([#771](https://github.com/RiotGames/developer-relations/issues/771), [#775](https://github.com/RiotGames/developer-relations/issues/775)).

- The game's log names the match (`LogLoadTimeMetrics: ... MatchId:`), so the right match is known without searching a match list.
- The log also gives each round's start. Kills carry `timeSinceRoundStartMillis`, so marker time is the logged round start plus that value.
- A kill in a round without a logged start gets no marker.

To confirm with a real match: whether the API counts from the start of the buy phase or from barriers down. Developers report the latter.

### When

After the match, like osu! scores today: a pending record next to the recording, retries with increasing delays, markers added when the data arrives. Riot doesn't document how soon a match is available. Nothing is fetched during a match.

Clipline stores the match ID and round starts with the recording. This is done by the app; the plugin gets no network access.

## What is stored

| Where | What |
|---|---|
| Helper | Its own secrets. Matches in memory for a few minutes, so a retry doesn't ask Riot again. No accounts or tokens, also not in the report database |
| Helper logs | Route, status and duration. No addresses, tokens, player or match IDs |
| PC, Windows Credential Manager | Access and refresh token, one entry each (an entry holds 2,560 bytes; real token sizes must be measured) |
| PC, `settings.json` | Account name and ID, and when the token expires |

**Disconnect** deletes the local entries and revokes access where the provider supports it.

## If something fails

- Recording never depends on the helper.
- Helper unreachable: pending records wait and retry.
- Access revoked: one notice asking to reconnect. VALORANT keeps its log markers.
- Two refreshes at once would invalidate each other's refresh token, so refreshing is done one at a time and the new token is saved before it is used.

## Existing osu! setups

They keep working. Settings show **Connect with osu!** first and the own-application fields under **Advanced**.

## Rules we have to follow

**osu!** ([terms](https://osu.ppy.sh/docs/index.html#terms-of-use)): at most 60 requests per minute. Whether that counts per user or for the whole shared application isn't stated. Clipline asks only after an osu! recording, never on a timer.

**Riot** ([VALORANT](https://developer.riotgames.com/docs/valorant), [general](https://developer.riotgames.com/policies/general)):

- Every product for players must be registered, with or without the API.
- No personal keys for VALORANT. A production key needs a website with terms of service and a privacy policy, and a demo or mockup of the flow. clipline.cc has neither page today.
- Players must opt in through RSO, and the app must say that linking makes their data public.
- The required "isn't endorsed by Riot Games" notice must be visible.

## Service

`clipline-support` is renamed to `clipline-helper` and gets the new routes. It already has the Rust and axum setup, CI, deployment, and handling of client addresses behind the proxy. Requests are limited per address and for each provider in total.

The sign-in and match code is its own module. It doesn't use the report database, the object storage or the administrator session.

**Addresses.** The new routes get their own address on clipline.cc, for example `auth.clipline.cc`, pointing at the same service. Each address only answers its own routes, so the administrator pages aren't reachable through the sign-in address. Players see this address while signing in, and Riot checks that the product's domain is ours.

**What the rename must not change:**

- `https://support.dain.cafe/api/v1/reports` is built into released versions, and `build.rs` accepts no other address. It has to keep working.
- The data folder `/var/lib/clipline-support`. A new path would start with an empty database.
- The `SUPPORT_*` variables, the storage bucket and the administrator's GitHub callback. New settings use `HELPER_*`.

**Shared risk.** The service that reads uploaded ZIP files now also holds the osu! and Riot secrets. The code forbids `unsafe` and never extracts those files, so this is acceptable. If it stops being so, the same image can run twice with different settings, without code changes.

A provider without configured secrets returns "not available", and Clipline hides its button. So osu! can launch while Riot reviews.

## Order

1. Rename to `clipline-helper`, with no change in behavior. Check that a report still arrives.
2. Helper: osu! sign-in, tested against a fake provider.
3. Clipline: **Connect with osu!**.
4. Terms, privacy policy and a mockup of the VALORANT flow on clipline.cc, then the Riot application.
5. After approval: RSO and the match endpoint.
6. Clipline: VALORANT match markers. Needs #660.

Steps 5 and 6 can be built earlier against made-up responses, but not confirmed.

## Not included

- Live data or overlays during a match
- Stats or markers for other players
- Match history beyond recorded matches
- Clipline accounts, or a connection to Clipline Cloud
