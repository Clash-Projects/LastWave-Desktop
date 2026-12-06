# YouTube Authentication Remediation Plan

## Goal

Make interactive sign-in understandable, keep multiple Google accounts and YouTube
channels isolated, and ensure session failures are reported accurately. Work in the
severity order below. Treat cookie values as credentials: never place them in logs,
fixtures, screenshots, or this document.

## P0 implementation checkpoint

The current changes implement Google's interactive sign-in URL, isolated account
WebView profiles, event-driven cookie capture when YouTube Music finishes loading,
profile-specific cookie persistence, isolated candidate sessions, generation-aware
channel switching, owned primary/brand channel selection, and scheduled session
maintenance. The sign-in window is hidden immediately after cookie capture.

The improved interactive login flow has been confirmed manually. The original
findings and acceptance criteria below remain the reference for follow-up work;
this checkpoint does not mark every P0 acceptance criterion complete. Cross-platform
and multiple-account live-session checks, along with the full planned concurrency,
fake-clock, and failure-backoff coverage, still need verification.

The findings are grounded in the current implementation, principally
`src-tauri/src/extractor/yt_web_login.rs`,
`src-tauri/src/extractor/yt_session_keeper.rs`,
`src-tauri/src/extractor/innertube_api.rs`,
`src-tauri/src/commands/extractor.rs`,
`src-tauri/src/storage/secure_store.rs`,
`src-tauri/src/extractor/ephemeral_webview_broker.rs`, and
`src/ui/settings/YtProfileChooser.svelte`.

## P1 implementation checkpoint

P1 now captures authenticated `SESSION_INDEX`, `DATASYNC_ID`/`datasyncId`, and
`VISITOR_DATA` in each candidate session. Requests use that session's account index
and visitor data in headers and body context. Primary and brand channel selections
retain the same Google account metadata. Account IDs derive from a SHA-256 digest
of the owning account's datasync identity; email, name, and avatar remain display
fields. Library and sync keys use the account ID and channel ID.

Legacy profiles retain their opaque references until their identity can be
verified. Verification merges matching legacy records and duplicate verified
identities, retaining channel metadata. Unresolved profiles remain separately
selectable. New credentials and the new roster must be durably recoverable before
obsolete credential keys are deleted.

Settings exposes **Remove this account** and **Sign out all accounts**. These are
local operations and issue no Google logout request. Removing the active account
selects another saved session without requiring a network request. Account
mutation and rotation use shared locking and generation checks; removed accounts
cannot be recreated by a late cookie response. Account snapshots are removed when
the account is removed, and all account snapshots are cleared on sign-out-all.

Liked songs and history propagate signed-out, throttling, transport, and unexpected
response failures through an IPC path that preserves errors. Successful empty
libraries are cached as successes. These surfaces reuse successful snapshots for
30 seconds and refresh synchronously afterward, allowing refresh errors to reach
the caller. Failed refreshes preserve the previous successful snapshot and visible
result. UI results and history caches are isolated by account and channel.
Authentication observations have three states; only explicit `logged_in=0` marks
a session stale. Unknown and malformed observations get bounded verification and
preserve stored credentials.

Both login and BotGuard evaluation now use Tauri's native evaluation callbacks.
The BotGuard loopback listener and wildcard CORS have been removed, eliminating
the unauthenticated HTTP callback endpoint. Native results are size bounded,
decoded as nullable JSON strings, and delivered through a per-evaluation one-shot
channel with a timeout.

Credential fallback on non-Windows uses AES-256-CTR with a random IV and a
HMAC-SHA-256 authentication tag. The encryption and MAC keys are held in a separate
OS keyring entry. Windows retains DPAPI. Temporary and final Unix files have mode
`0600`; temporary writes reject symlinks and use atomic replacement. Without a
usable protected key, new credentials remain in memory and the connection UI
reports that the session will need reconnecting after restart. No new plaintext
fallback is written. Existing plaintext fallback is encrypted when the protected
key becomes available; if it is unavailable, the legacy source is retained for
recovery rather than deleted during a failed migration. Unreadable encrypted
fallbacks are preserved and cannot be replaced by an empty map. The roster stores
metadata and credential references; the active pointer and auth bundle reuse the
per-account secret instead of duplicating its cookies after successful migration.

Automated coverage includes nonzero account indexes, primary/brand request headers
and body metadata, three-state observations, empty-success versus typed failures,
snapshot retention, account removal and late rotations, legacy duplicate merging,
encryption integrity and file permissions, interrupted writes, and frontend
failure and identity-switch handling. Live multiple-account, platform keyring,
Google sign-in, and native BotGuard checks on Windows/macOS/Linux still require
manual validation. Deterministic encryption tests do not replace those OS checks.

## Severity Order

### P0 — Sign-in and account integrity

#### 1. Send interactive sign-in to Google's sign-in page

**Problem:** Interactive sign-in currently opens `https://music.youtube.com/`.
A signed-out user lands on the public home page instead of Google's sign-in flow.
Silent refresh should continue opening YouTube Music directly.

**Steps:**
1. Keep `LOGIN_URL` set to `https://music.youtube.com/` for silent refresh.
2. Add `SIGN_IN_URL` for Google's YouTube sign-in flow, with a URL-encoded
   `continue=https://music.youtube.com/` destination.
3. Use `SIGN_IN_URL` for the first launch in `run()` and for
   `reload_login_page()`.
4. In `wait_for_login()`, retry interactive blank/error pages and passkey stalls
   with `SIGN_IN_URL`; use `LOGIN_URL` for those retries during silent refresh.
5. Keep `refresh_silently()` on `LOGIN_URL`.

**Acceptance:** A signed-out interactive flow shows Google's sign-in UI and returns
to YouTube Music after sign-in. Silent refresh remains hidden and continues to load
YouTube Music directly. Add unit tests for URL selection in interactive and silent
retry paths.

#### 2. Add an account without logging out the existing account

**Problem:** `sign_in_fresh()` navigates the shared auth WebView to Google's logout
URL before starting sign-in. It is not established that this always revokes the
app's copied cookie jar, but the behavior conflicts with the UI promise that adding
an identity does not sign others out.

**Steps:**
1. Remove the logout navigation from the add-account flow. Keep logout only behind
   an explicit, clearly scoped user action.
2. Isolate interactive sign-in contexts so one account's WebView storage cannot
   silently replace another's. Use a temporary staging context until the new
   account identity is known, then assign an opaque per-account context key.
3. Before retaining per-account WebView profiles, decide how rotated HTTP cookies
   stay synchronized with each WebView jar. If synchronization is unavailable,
   do not later reopen a stale duplicate jar; define a disposable-context and
   recovery policy instead.
4. Ensure separate live WebViews never share a WebView data directory.
5. Verify with disposable test accounts that adding and switching accounts leaves
   the other saved sessions usable.

**Acceptance:** Adding account B does not issue a logout request for account A;
both saved profiles remain selectable and independently verifiable. Add a
regression test that the add-account path does not navigate to `LOGOUT_URL`.

#### 3. Persist cookie rotations to the correct account profile

**Problem:** HTTP response cookies update the active connection and secure-store
cookie entry. The profile roster is separate, and the existing
`set_on_cookies_rotated` callback is not registered. An inactive profile can
therefore retain an obsolete jar.

**Steps:**
1. Give every saved account a stable opaque `account_id`; do not use the email as
   the credential key.
2. Register the rotation callback during app-state setup.
3. Pass the identity and generation of the session whose request received the
   `Set-Cookie` headers to the callback.
4. Update only that profile's credential record. Make the update atomic and reject
   stale callbacks after account removal, sign-out, or replacement by a newer
   session.
5. Keep the profile roster as metadata/references rather than duplicating every
   cookie jar inside one large serialized value.

**Acceptance:** A rotation updates the active profile and no other profile;
rotation racing with sign-out or account replacement cannot restore deleted or
older credentials. Cover these cases with tests.

#### 4. Stop swapping the global connection for identity lookups

**Problem:** `resolve_identity_for()` and `fetch_channels_for()` temporarily replace
the global connection, await network requests, and then restore it. Concurrent
requests can run under the temporary identity. `connect_as()` also installs a
candidate connection before verification completes.

**Steps:**
1. Introduce an immutable `YtSession`/request context containing the cookie jar,
   account identity, auth-user index, visitor data, and active channel.
2. Make request construction accept that context explicitly; do not read a
   temporarily replaced global connection inside account-scoped operations.
3. Implement identity resolution and channel listing as candidate-session
   requests that never mutate the active connection or its caches.
4. Verify a candidate session first. Only after verification succeeds, atomically
   install it as active and persist the active-profile pointer.
5. Add concurrency tests with two candidate sessions and an in-flight active
   account request. Assert that each request uses only its captured identity.

**Acceptance:** Candidate identity/channel lookups have no observable effect on
the active connection, its cookies, or its caches, even when requests overlap.

#### 5. Make channel switching generation-safe

**Problem:** Switching identity currently reconnects and verifies a whole
connection. There is no explicit generation used consistently to reject results
started under the previous account/channel.

**Steps:**
1. After the immutable session refactor, implement a channel-only switch by cloning
   the active session with the selected `page_id`.
2. Persist the switch and increment a monotonic session/channel generation in one
   operation.
3. Capture that generation when each account-scoped request starts.
4. Before publishing a response or mutating a cache, discard it if its captured
   generation is no longer current.
5. Key account caches by account ID and channel/page ID; invalidate affected
   account surfaces on switch and sign-out.

**Acceptance:** Responses started before a switch cannot overwrite the new
channel's UI or cache. Test late success and late failure responses.

#### 6. Restore the primary channel and scope all channel choices to their owner

**Problem:** `parse_switcher_channels()` drops entries without a page ID, and the
switch dialog consequently cannot select the primary account channel. The
switcher parser also needs an explicit ownership filter when multiple Google
accounts are present.

**Steps:**
1. During channel-list parsing, identify the selected Google account and its
   `datasyncId` before collecting its managed brand channels.
2. Keep the selected primary account entry even when its `page_id` is empty; use
   the empty string to represent the primary channel.
3. Include only brand channels owned by that same account. Do not infer ownership
   from display names or list order.
4. Ensure the frontend renders the primary entry and passes its empty page ID
   through the existing switch command.
5. Add fixtures for a primary-only account, one account with multiple brand
   channels, and a switcher payload containing more than one Google login.

**Acceptance:** The primary channel is always selectable, and no channel belonging
to another Google account appears in the current profile's channel list.

#### 7. Schedule rate-limited session rotation and recover beyond one app run

**Problem:** LastWave absorbs eligible `Set-Cookie` headers and rotates during
recovery, but has no periodic rotation task. Automatic recovery is limited to one
attempt per app run.

**Steps:**
1. Add a background maintenance task for connected sessions, targeting an
   approximately 10-minute rotation interval.
2. Enforce a per-session minimum interval between rotation attempts (start with at
   least 60 seconds), single-flight execution, and jitter/backoff on failures.
3. Decide and document whether inactive saved profiles are rotated on schedule or
   verified/rotated when selected. If inactive jars are not rotated, switching to
   one must refresh and verify it before activation.
4. Separate routine HTTP rotation from silent-WebView recovery. Give WebView
   recovery a cooldown and bounded exponential backoff; reset the one-attempt
   guard only after the cooldown rather than immediately retrying.
5. Add fake-clock and mocked-transport tests for cadence, minimum gap, concurrency,
   failure backoff, and account switching during rotation.

**Acceptance:** A long-running app can keep a valid session fresh without
overlapping rotation calls or repeatedly opening recovery WebViews.

### P1 — Correctness, error reporting, and security

#### 8. Capture and use per-session authentication metadata

**Problem:** Authenticated requests use a general web-config visitor ID, and the
auth-user header is currently fixed to `0` for page-ID requests and omitted
otherwise.

**Steps:**
1. During candidate-session bootstrap, capture the account's `SESSION_INDEX`,
   `datasyncId`, and signed-in `VISITOR_DATA` alongside its cookies.
2. Carry these fields in the immutable session context and persist them with the
   account record.
3. Send the session's actual auth-user index on authenticated calls, and its
   visitor data consistently in both request headers and body context.
4. Keep the channel `page_id` separate from the Google account's session index.
5. Test a nonzero session index, a primary channel, and a brand channel.

**Acceptance:** Requests for two accounts use distinct session metadata; switching
channels changes only the page ID and generation, not the Google account index.

#### 9. Separate account identity from email

**Problem:** Profile persistence is conditional on a non-empty email and profile
lookup/switching uses email. Email can be missing or change; it is also not a
reliable way to decide which brand channels belong to an account.

**Steps:**
1. Use the authenticated `datasyncId` (or a stable derived opaque identifier) as
   the internal account key.
2. Keep email, account name, and avatar as mutable display fields.
3. Persist an account even when email resolution fails, provided the session has a
   verified stable identity.
4. Migrate existing email-keyed profiles without discarding their cookies or
   channel selections; handle duplicate and unresolved identities explicitly.

**Acceptance:** Profiles remain addressable with missing or changed email, and
existing saved profiles survive migration.

#### 10. Distinguish removing one account from signing out all accounts

**Problem:** `yt_sign_out()` clears the complete profile roster and active
connection, while also navigating the shared auth WebView to Google's logout URL.

**Steps:**
1. Add a “Remove this account” operation that deletes only the selected local
   credential and its profile metadata.
2. Select another saved profile if available; otherwise leave the app disconnected.
3. Add an explicit “Sign out all accounts” operation that clears all local
   profiles and active pointers.
4. Decide separately whether either action should log out a Google WebView context;
   never silently use a shared logout context to remove one local profile.
5. Add tests for one-account removal, removal of the active account, and sign-out
   all, including cleanup of rotation callbacks and caches.

**Acceptance:** Removing one account preserves all other credentials; sign-out all
removes every local account and cannot be undone by a late rotation callback.

#### 11. Preserve typed failures for liked songs and history

**Problem:** `fetch_liked_songs()` and `fetch_yt_history()` return empty vectors
when disconnected or when the request fails. The UI cannot distinguish a genuinely
empty library from a network or authentication failure.

**Steps:**
1. Return a typed result from these methods rather than converting errors to an
   empty vector.
2. Classify at least signed-out, throttled, offline/transport, and unexpected or
   parse-changed responses. Reuse `InnerTubeError` where suitable and add variants
   only when they preserve actionable distinctions.
3. Update library providers and UI state so a failure does not overwrite a
   previously loaded good result with an empty success.
4. Show retry/authentication guidance appropriate to the error class.
5. Add tests proving empty-success and each failure state remain distinct.

**Acceptance:** A valid empty library displays as empty; network, auth, and parse
failures display as failures and do not erase the last good cached view.

#### 12. Use three-state signed-out detection

**Problem:** `looks_signed_out()` honors an explicit `logged_in` flag, but falls
back to treating missing `contents` or a `SIGN_IN` string as signed out. Transient
or changed responses can therefore mark a valid session stale.

**Steps:**
1. Replace the boolean heuristic with `SignedIn`, `SignedOut`, and `Unknown`.
2. Treat explicit `logged_in=1` and `logged_in=0` as authoritative observations.
3. Treat missing contents, sign-in text without the explicit flag, malformed
   responses, and transient HTTP failures as `Unknown`.
4. On `Unknown`, run a bounded verification/retry; do not sign out or erase profile
   data based on that observation alone.
5. Add table-driven tests for explicit flags, missing fields, consent/error pages,
   and malformed payloads.

**Acceptance:** Only an explicit signed-out result can mark a profile signed out;
unknown observations trigger a retry and preserve the stored session.

#### 13. Authenticate loopback WebView evaluation callbacks

**Problem:** The login and BotGuard WebViews return JavaScript results to local
loopback servers using sequential request IDs and permissive CORS responses.

**Steps:**
1. Generate an unguessable per-WebView-session token and require it on every
   callback; do not rely on the ephemeral port or sequential ID as authentication.
2. Validate HTTP method, exact callback path, token, request origin/host where
   available, and pending evaluation ID before consuming a result.
3. Replace wildcard CORS with the narrowest origin policy compatible with the
   expected Google/YouTube and BotGuard flows.
4. Bound request size and parsing time; reject malformed, expired, duplicate, and
   unsolicited callbacks.
5. Evaluate whether Tauri's native evaluation callback can replace the bridge.
6. Add tests for missing/wrong tokens, wrong origins, stale IDs, oversized input,
   and valid callbacks.

**Acceptance:** A page that can reach localhost but lacks the session token cannot
read or satisfy a pending evaluation.

#### 14. Reduce plaintext credential fallback

**Problem:** `SecureStore` uses the OS keyring where possible. On non-Windows,
fallback values are plain serialized data in an owner-only Unix file; the fallback
also exists for oversized or unavailable keyring entries. Windows fallback is
DPAPI-protected.

**Steps:**
1. Store each account's cookie secret in a separate keyring entry, keyed by the
   opaque account ID, instead of storing all cookies in one oversized roster.
2. Keep only non-secret profile metadata and references in the roster.
3. Encrypt the non-Windows fallback with a platform-appropriate protected key, or
   define an explicit unavailable-keyring policy that avoids silently persisting
   plaintext credentials.
4. Retain owner-only permissions as defense in depth; verify permissions on both
   temporary and final files and on migration paths.
5. Migrate existing `YT_COOKIES` and `YT_PROFILES` values safely, verify recovery,
   then remove obsolete copies. Never log values during migration.
6. Test keyring success, keyring unavailable, oversized values, interrupted
   migration, and restart recovery on supported operating systems.

**Acceptance:** No non-Windows fallback contains readable cookie values; existing
profiles remain recoverable after upgrade or a failed migration.

### P2 — Platform validation and maintainability

#### 15. Test Windows device-bound session behavior

**Problem:** Upstream code disables device-bound session features in its Google
login WebView because copied cookies may stop working later. This is a hypothesis
to validate on LastWave, not a behavior to disable blindly.

**Steps:**
1. Reproduce with a disposable Google account and record WebView2 version, app
   version, sign-in path, and cookie-rotation outcome.
2. Test copied-cookie verification immediately and after several hours, restart,
   and silent refresh, with a control flow that does not alter browser flags.
3. If failures correlate with device-bound session behavior, test a narrowly
   scoped WebView2 configuration in the auth WebView only.
4. Review security implications and provide a supported fallback before shipping
   any feature-flag change.

**Acceptance:** A change is made only if a reproducible failure is fixed without
weakening unrelated WebViews or the user's system browser.

#### 16. Split `innertube_api.rs` after behavior stabilizes

**Problem:** The module is over 11,000 lines and combines session, transport,
account, library, and player responsibilities. This is maintainability work, not
a prerequisite for the correctness fixes above.

**Steps:**
1. Complete the immutable request-context work and its tests first.
2. Extract internal modules in small, behavior-preserving changes: `session`,
   `transport`, `accounts`, `library`, and `player`.
3. Keep public command and IPC types stable during the extraction.
4. Run focused Rust tests after each extraction, then the full relevant test suite.

**Acceptance:** Module extraction introduces no behavior changes and leaves the
same focused tests passing.

## Delivery Sequence

1. Add tests and fixtures for the current failures without storing real cookies.
2. Ship P0 steps 1–3: correct interactive sign-in URL, remove implicit logout,
   and make rotated profile credentials durable.
3. Ship P0 steps 4–7: immutable session requests, generation-safe switching,
   owned primary/brand channel listing, and scheduled per-profile maintenance.
4. Ship P1 steps 8–10: per-session metadata, stable account IDs, and scoped
   account removal/sign-out.
5. Ship P1 steps 11–14: typed library outcomes, three-state auth detection,
   authenticated loopback callbacks, and secure credential migration.
6. Validate P2 step 15 on Windows before making a platform-specific change.
7. Perform P2 step 16 as follow-up structural work after the behavior is covered.

## Cross-Platform Verification Checklist

- Interactive sign-in: signed-out user, existing account, add account, cancel,
  blank/error retry, and passkey-stall retry.
- Silent refresh: remains hidden, does not navigate through an interactive-only
  login path, and does not wipe another account's WebView data.
- Multiple identities: add, activate, rotate, remove one, restart, and activate a
  second account while requests for the first are still in flight.
- Channels: primary account and owned brand channels are selectable; foreign
  Google-account channels are not; late responses cannot cross channel epochs.
- Auth/library states: empty success, signed out, throttled, offline, and changed
  response schema remain distinct.
- Storage/bridge: test keyring and fallback paths, migration recovery, file
  permissions, invalid callback tokens, and callback cleanup.
- Platforms: Windows WebView2, macOS WKWebView, and Linux WebKitGTK.
