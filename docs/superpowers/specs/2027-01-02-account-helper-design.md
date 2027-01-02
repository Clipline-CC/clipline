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
2. The helper sets a short-lived cookie and redirects to the provider. `state` is encrypted and holds provider, port, hash, the cookie's value and a five-minute expiry. Riot sign-in also uses PKCE, which Riot supports. osu! doesn't document it.
3. The provider returns to `/callback/{provider}`. The helper checks that the cookie matches, so a sign-in started in another browser isn't accepted. It encrypts the authorization code with provider, hash and the same expiry, and redirects to `http://127.0.0.1:{port}/{random path}`.
4. Clipline posts the encrypted code and its verifier to `/token/{provider}`. The helper checks them, exchanges the code and returns the sign-in.
5. Clipline shows the account name and connects it only after the player confirms, also the first time.

The cookie proves which browser started the sign-in, but not that the code belongs to it. For Riot, PKCE proves that. For osu! it has to be tested before launch whether a wrong PKCE verifier is refused. If it isn't, someone who controls the player's browser traffic could slip in a code for another account. The confirmation is then the protection, and we accept the rest: osu! access is read-only and the worst result is another player's scores.

For osu!, Clipline gets osu!'s own tokens, because it calls osu! directly. For Riot it gets encrypted tokens that only the helper can read, since every Riot call goes through the helper. That also proves the player signed in through Clipline, not just anywhere.

Clipline opens its port before the browser and only for itself, accepts one result on the random path, and closes it on success, cancel or timeout. A code works once; a failed exchange starts over and isn't repeated.

Why this shape:

- The result only reaches the computer whose browser signed in. Someone who sends a victim a sign-in link gets nothing, which a "start here, poll there" flow would not guarantee.
- No token appears in a URL or in browser history.
- The redirect host is fixed to `127.0.0.1`; only the port is variable.

`/refresh/{provider}` exchanges a refresh token and stores nothing.

## VALORANT matches

`POST /valorant/match` takes the encrypted Riot sign-in, the match ID and the region. The region is one of a fixed list.

1. The helper asks Riot who the token belongs to. Clipline can't name a player itself.
2. It fetches the match with the production key and refuses if that player didn't play in it. This check also runs when the match is still in memory from someone else's request. "Not found" and "not yours" look the same.
3. It returns only what markers need, newly built from known fields: per round, the player's own kills, deaths and assists with their time in the round, the weapon for kills, the player's own plants and defuses, whether their team won, and the final score. Nothing identifies other players, because they haven't opted in. In deathmatch even the team ID is a player's ID, so team IDs aren't passed on.

A refused request still costs one lookup. So lookups are limited per player as well as in total, and repeated requests for a missing match are answered from memory. When Riot asks to wait, all requests to that region wait.

### Placing markers in the video

`gameStartMillis` can't be used. It is the "match found" time, and one report measured kills about 103 seconds early ([#771](https://github.com/RiotGames/developer-relations/issues/771), [#775](https://github.com/RiotGames/developer-relations/issues/775)).

- The game's log names the match (`LogLoadTimeMetrics: ... MatchId:`), so the right match is known without searching a match list.
- The log also gives each round's start. Kills carry `timeSinceRoundStartMillis`, so marker time is the logged round start plus that value.
- Round numbers must come from the log, not from counting. After rejoining in the middle of a match, the first round seen isn't round 1, and a missed round would shift all later ones. The numbered round end confirms which round a start belongs to.
- A kill in a round without a confirmed start gets no marker. So does one outside the saved video.

To confirm with a real match, for kills, plants and defuses separately: whether the API counts from the start of the buy phase or from barriers down. Developers report the latter, Riot doesn't document it. Until confirmed against the video, these markers stay off.

### When

After the match, like osu! scores today: a pending record next to the recording, retries with increasing delays, markers added when the data arrives. Riot doesn't document how soon a match is available. Nothing is fetched during a match.

Clipline stores the match ID, the round starts and the connected account with the recording. This is done by the app; the plugin gets no network access. "Only recorded matches" is Clipline's behavior. The helper can't check it.

## What is stored

| Where | What |
|---|---|
| Helper | Its own secrets. Matches in memory for a few minutes, so a retry doesn't ask Riot again. No accounts or tokens, also not in the report database |
| Helper logs | Route, status and duration. No addresses, tokens, player or match IDs |
| PC, Windows Credential Manager | Access and refresh token, one entry each (an entry holds 2,560 bytes; real sizes must be measured, including encryption) |
| PC, `settings.json` | Account name and ID, and when the token expires |

**Disconnect** deletes the local entries and revokes access where the provider supports it.

## If something fails

- Recording never depends on the helper.
- Helper unreachable: pending records wait and retry.
- Access revoked: one notice asking to reconnect. VALORANT keeps its log markers.
- Two refreshes at once would invalidate each other's refresh token. So connecting, refreshing and disconnecting happen one at a time, and a late result for an old connection is dropped.
- A new refresh token is saved first and never rolled back. `credential_transaction.rs` restores the old value when saving settings fails, which would destroy the only working token here, so it isn't used for this.
- If the PC or helper stops between the provider's answer and that save, the player has to connect again. This can't be fully prevented.
- Errors from osu! or Riot are turned into our own short messages before they reach logs or files next to recordings.

## Which account a recording belongs to

Pending osu! scores don't record an account today. If someone else connects on the same PC, their plays could be added to earlier recordings. New pending records store the account, and wait if another one is connected.

Recordings made before this change, or while no account was connected, don't say whose they are. Clipline doesn't guess. It keeps the plays it detected itself and asks once after connecting: "12 osu! recordings have no account. Add scores from *name*?" Without a yes they stay as they are.

## Existing osu! setups

They keep working. Settings show **Connect with osu!** first and the own-application fields under **Advanced**.

## Rules we have to follow

**osu!** ([terms](https://osu.ppy.sh/docs/index.html#terms-of-use)): at most 60 requests per minute. Whether that counts per user or for the whole shared application isn't stated. This must be known before everyone shares one application, because Clipline calls osu! directly and the helper can't enforce a total. They also ask not to poll the same user more than once a minute. Today, unfinished records are retried on a timer and **Test** can cause two fetches in a row, so a minimum wait per user and a limit on retries are added.

**Riot** ([VALORANT](https://developer.riotgames.com/docs/valorant), [general](https://developer.riotgames.com/policies/general)):

- Every product for players must be registered, with or without the API.
- No personal keys for VALORANT. A production key needs a website with terms of service and a privacy policy, and a demo or mockup of the flow. clipline.cc has neither page today.
- Players must opt in through RSO, and the app must say that linking makes their data public.
- The required "isn't endorsed by Riot Games" notice must be visible.

## Service

`clipline-support` is renamed to `clipline-helper`. One repository and one image, running as two services:

| | Support | Accounts |
|---|---|---|
| Address | `support.dain.cafe`, unchanged | On clipline.cc, for example `auth.clipline.cc` |
| Does | Reports, inbox, changelog | Sign-in and matches |
| Has | Database, storage, GitHub sign-in | osu! and Riot secrets |

A setting chooses the role at startup, and each role only reads its own settings. This needs a code change: today the program always requires the database and storage. Without the setting it runs as support, so the current deployment continues unchanged.

Why two: support unpacks uploaded ZIP files in memory before its upload limits apply. Many uploads at once could slow or stop sign-in, and a stop during a refresh can cost a player their connection. It also keeps the secrets away from the code that handles strangers' files, and the administrator pages don't exist at the sign-in address.

Requests to accounts are limited per address and for each provider in total. How Railway passes on the client address has to be checked first: the current code trusts the first `X-Forwarded-For` entry, which a client may be able to set itself. The same applies to the report limits today.

**Starting point.** The live support service doesn't run `master`. It runs the branch `atlas-sync-20261210`, which has the encrypted database, the MCP endpoint and the Railway files. That has to be in `master` before the rename, or a deployment from `master` can't read the live settings or database.

**What the rename must not change:**

- `https://support.dain.cafe/api/v1/reports` is built into released versions, and `build.rs` accepts no other address. It has to keep working.
- The changelog addresses under `/api/v1/changelog`, which clipline.cc reads, including how entries are written.
- The data folder `/var/lib/clipline-support` and the volume behind it. Either one changing would start with an empty database.
- The `SUPPORT_*` variables, the storage bucket, backup names, the session cookie and the administrator's GitHub callback. New settings use `HELPER_*`.

Before and after the rename: an old report and its ZIP open, both changelogs show their entries, and a new report arrives.

A provider without configured secrets returns "not available", and Clipline hides its button. So osu! can launch while Riot reviews.

## Order

1. Rename to `clipline-helper`, with no change in behavior.
2. Helper: the accounts role with osu! sign-in, tested against a fake provider.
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
