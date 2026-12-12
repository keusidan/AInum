# Collaboration protocol v1: sharing model access without sharing the API key

Status: implemented in Rust (`rust/src/collab/` = pure logic, `relay/` = server). A Dart implementation is to be written from this
document and `vectors/*.json`. Where this text and a vector disagree, the vector is right (and the text is a bug).

## 1. What this is

An **owner** has an API key for a model provider. A **guest** wants to use some of the owner's models. The guest asks, the owner
approves with limits, and from then on the guest can use an OpenAI-compatible endpoint with a **grant token**. The owner's key is
**never handed over**: the request is forwarded to the owner's own device (the **owner agent**), which adds the key locally, calls
the provider and streams the answer back. A small **relay** server (anyone can run one) is the meeting point.

```
 Guest app                         Relay                         Owner agent (owner's device)
 (OpenAI-style client)        (rendezvous + metering)            (holds the key in its secret store)
      |  POST /v1/chat/completions   |                                   |
      |  Authorization: Bearer agt_… |  job frame over the owner socket  |
      |----------------------------->|---------------------------------->|  checks grant, adds key,
      |                              |                                   |  calls the provider
      |  SSE chunks, unchanged       |  job_chunk frames                 |
      |<-----------------------------|<----------------------------------|
```

Non-goals of v1: group sharing, payments, content filtering, key hand-over, relay-side key storage ("relay when away"), end-to-end
encryption (see section 13), multiple relays for one owner.

## 2. Roles and what each of them sees

| Role | Holds | Sees |
|------|-------|------|
| Owner / owner agent | the real API key (own secret store), its Ed25519 key, the grants it approved | everything of every request it serves (prompts, answers), guest name and key fingerprint |
| Guest | its Ed25519 key, its grant token | its own traffic, its grant (scope, remaining budget, expiry) |
| Relay | owner public keys, guest public keys, **hashes** of tokens and pairing codes, grants and counters, usage log (time, model, token counts, status) | **prompts and answers in transit** (they pass through its memory), IP addresses of guests and owners |

The relay never receives the API key (the owner agent adds it after the job left the relay), never stores a token in clear, and never
stores or logs prompt or answer text. It does see them while forwarding. **TLS between all parties is required in production**; the
relay itself speaks plain HTTP and is meant to sit behind a TLS-terminating reverse proxy. An operator of a relay can read the traffic
of its users: choose a relay you trust, or run your own.

## 3. Decisions and their reasons

Decisions D1 to D26 were made by the implementer on the owner's behalf where the brief left room; the brief itself fixed: owner-side
proxy, relay as rendezvous only, OpenAI-compatible guest endpoint, scope contents, reject-not-clamp, 503 when the owner is offline.

| # | Decision | Reason |
|---|----------|--------|
| D1 | Token = `agt_` + base64url(32 random bytes), 47 chars. Stored form = lower-case hex SHA-256 of the token text. | 256 bits cannot be guessed, so an unsalted fast hash is enough (no password-style stretching); the prefix lets scrubbers and secret scanners find tokens. |
| D2 | The relay mints the token at approval and hands it out **once**, on the guest's first signed poll after approval; the clear text is kept in memory only until then. If the relay restarts first, the poll answers `token_state: "lost"` and the guest asks again. | Brief says "relay mints". Alternative considered: the guest generates the token and sends only its hash with the request; that needs no clear text on the relay at all and cannot be lost, at the price of the relay trusting the guest's randomness. Easy to switch in v2. |
| D3 | Request signing is optional per grant (`require_signature`, default **false**). Signature = Ed25519 over a canonical string (section 5) made with the guest key the grant is bound to. | A stock OpenAI client can only send a bearer token, so the default must work without signing (brief: existing GUI/CLI provider code works unchanged). Owners who want protection against a stolen token turn the requirement on; AInum clients sign. |
| D4 | Owners authenticate with signed requests only (header `X-Ainum-Owner` + the same signature scheme, subject `owner:<id>`); there is no owner bearer secret. | One mechanism, no long-lived secret that crosses the wire, replay-protected. The owner key lives in the secret store. |
| D5 | Guests need an **invite** = owner id + pairing code (10 characters, about 50 bits, shown `ABCDE-FGHJK`) to file a request. The relay stores `SHA-256("ainum-pairing-v1\n" + owner_id + "\n" + normalized code)`. The owner can rotate it. Wrong codes are throttled per owner and per address. | Stops strangers who guess or scrape owner ids from filling an inbox. 50 bits plus throttling makes online guessing impractical; the code is an anti-spam gate, not a credential for model access (the owner's approval is). |
| D6 | Scope = models, budget (tokens, period), requests per minute, max concurrency, routes, tools flag, signature flag; lifetime `ttl_secs` default 86400 (24 h). Budget windows are fixed windows counted from the grant's creation (`floor((now-created)/period)`), or a single lifetime budget (`period_secs: null`). | Deterministic and simple to port; a rolling window would need per-request history. |
| D7 | Over-limit values are **rejected**, never clamped: scopes (section 6), edits, the guest's requested scope, and individual requests (a request whose own `max_tokens` does not fit in the remaining budget gets `429 budget_exceeded` and is not forwarded with a smaller limit). | Brief. Silent clamping hides what was actually granted. |
| D8 | Budget admission reserves an estimate: `ceil(body_bytes/3)` plus `max_completion_tokens ?? max_tokens ?? assumed_max_tokens` (default 4096) times `n`; the reservation is replaced by the **actual** usage when the request ends (upstream `usage`, else an estimate from the text seen). | The cost is unknown before the call. `bytes/3` over-counts English (about 4 bytes/token) and is close for Japanese (3 bytes/char, about 1 token/char), i.e. it errs on the safe side. Actual usage can exceed the estimate, so a budget can be overshot by one request. |
| D9 | Two enforcement points. The relay admits and meters (fast rejection, serves `/v1/models` while the owner is offline). The owner agent keeps its **own** copy of the grants the owner approved and enforces them again (grant state, model, route, tools, budget, rpm, concurrency, and the guest signature if required). | The relay is trusted for availability, not for integrity: a compromised relay must not be able to spend the owner's key on models or limits the owner never approved. |
| D10 | `GET /v1/models` is answered by the relay from the grant (only the granted models). | Works when the owner is offline; the guest's model list can never show models that would be refused, because it is not configured on the guest side. |
| D11 | Status mapping: unknown token, revoked, expired: `401`. Paused, model/route/tools not granted: `403`. Budget, rpm, concurrency, per-address limits: `429` (+ `Retry-After`). Owner offline: `503 owner_unavailable`. | Standard clients treat 401 as "key no longer valid"; 403 as "refused"; 429 as "retry later". |
| D12 | A provider answer `401/403/407` is reported to the guest as `502 upstream_auth_failed` without the body; other provider errors pass their status with the body cut to 16 KiB and scrubbed of the key in all its encodings (`secrets::redaction`). | A broken owner key must not look like a bad guest token, and providers sometimes echo (part of) the key in error text. |
| D13 | Owner offline: `503`, nothing is queued. Pending **access requests** are kept (default 24 h) and re-sent when the owner reconnects. | Brief: no queueing of anything that carries content or secrets; a request is only a name and a note. |
| D14 | No end-to-end encryption in v1. | An unchanged OpenAI-style client talks plain JSON to the relay, so the relay must read it; E2E needs a guest-side shim. Sketch in section 13. |
| D15 | The relay keeps state in memory; an optional JSON snapshot (`--state-file`) holds owners, requests, grants (token **hashes**), counters and usage logs, never keys, tokens, pairing codes or prompts. Written atomically, mode 0600 on Unix. | "Anyone can run it" with zero dependencies; the file is inspectable. |
| D16 | Owner registration is open by default (limited by `max_owners` and per-address rate), with an optional operator-set registration code. There is no admin API. | Brief: admin-free. A public relay can still be closed with one setting. |
| D17 | A request from a blocked guest key is answered like a normal one but is `denied` at once and never shown to the owner. | The owner is not pestered and the blocked party learns nothing more than a refusal. |
| D18 | Usage log per grant: time, model, prompt tokens, completion tokens, HTTP status. Capped (default 1000 entries). | Brief: counters only, no content. |
| D19 | The relay crate depends on `arce_base` and uses the same metering, signing and scope code as the agent. | One implementation of the rules; vectors keep the Dart port honest. |
| D20 | Tools/functions are off unless the scope says `allow_tools`; the only route is `chat`. | Brief. Fewer ways for a guest to cause side effects on the owner's account. |
| D21 | Revoke, pause and expiry stop an answer that is **already running**, at once: the owner agent aborts its provider call, the relay ends the guest's answer, and what was used so far is charged. An edit (scope, ttl) still applies to the **next** request. A cut request is never revived by a resume. Details in sections 8, 9, 10 and 11. | The owner decided that taking access away must also stop the spending that is going on right now; the tokens already served are paid either way and stay in the ledger. |
| D22 | An edit replaces the whole scope and is validated like an approval; a changed `period_secs` changes the window boundaries (they are always relative to `created_at`). Expired and revoked grants cannot be edited (final). | Simple rules, no partial-merge ambiguity. |
| D23 | Revoked and expired grants stay in the relay for 7 days (so the guest can read why it stopped), then are deleted. | Better error messages; bounded memory. |
| D24 | The relay binds `127.0.0.1:8787` unless told otherwise. | Safe default; a public bind is a deliberate step behind TLS. |
| D25 | A blocked/denied/expired request is final; the guest files a new one. A guest may have one pending request per key and owner. | Keeps the owner's inbox clean. |
| D26 | Time is unix seconds everywhere; signature window 300 s (configurable). | Simple, language-neutral. |

## 4. Encodings and identifiers

* **base64url**: RFC 4648 section 5 alphabet, **no padding**. Used for keys, signatures, nonces, token bytes. Decoders must reject padding and other alphabets.
* **hex**: lower-case.
* **Ed25519**: RFC 8032, 32-byte seed = private key, 32-byte public key, 64-byte signature. Verifiers must use *strict* verification (reject non-canonical signatures). A public key is valid only if it decodes to a point on the curve.
* **ids**: `own_`, `req_`, `grt_`, `job_` + 24 lower-case hex digits (96 random bits). Ids are not secrets.
* **token**: `agt_` + base64url(32 random bytes). `token_hash = hex(SHA-256(utf8(token)))`. Vectors: `vectors/tokens.json`.
* **fingerprint** of a public key: first 16 hex digits of `SHA-256(32 key bytes)` in groups of four: `1a2b-3c4d-5e6f-7a8b`. Shown to the owner so it can verify the guest out of band.
* **pairing code**: 10 characters from `ABCDEFGHJKLMNPQRSTUVWXYZ23456789`, displayed as `XXXXX-XXXXX`. Normalization: remove whitespace and `-`, upper-case. Stored form: see D5.
* **log scrubbing**: before any text that might contain a request header reaches a log, replace `agt_<base64url…>` by `agt_[redacted]` and `Bearer <value>` by `Bearer [redacted]` (vectors: `redaction`).

## 5. Request signing

Used by guests (grant requests, request polling) and owners (all management calls and the owner socket).

Headers: `X-Ainum-Timestamp` (unix seconds, decimal), `X-Ainum-Nonce` (16 to 64 characters of `[A-Za-z0-9_-]`; clients send 22 characters = 16 random bytes in base64url), `X-Ainum-Signature` (base64url Ed25519 signature).

Signed text (lines joined with LF, no trailing LF; fields must not contain CR or LF):

```
AINUM-SIG-V1
<subject>
<METHOD, upper-case>
<target: path and query exactly as sent, e.g. /v1/chat/completions>
<timestamp>
<nonce>
<lower-case hex SHA-256 of the body bytes (of the empty string for no body)>
```

The **subject** names whose key signs and prevents a signature from being used in another context:

| Used for | Subject | Key |
|----------|---------|-----|
| chat/models/grant calls of a grant that requires signatures | `grant:<grant_id>` | the guest key the grant is bound to |
| `GET`/`DELETE /v1/collab/requests/<id>` | `request:<request_id>` | the guest key in the request |
| all `/v1/collab/owner/*` calls, owner socket | `owner:<owner_id>` (+ header `X-Ainum-Owner: <owner_id>`) | the owner key |
| `POST /v1/collab/owners` (registration) | `register:<owner public key>` | the key being registered (proof of possession) |

Verifier, in this order (error code in brackets): nonce shape (`signature_nonce_invalid`); `|now - timestamp| <= skew` with skew 300 s by default (`signature_timestamp`); signature (`signature_invalid`, `signature_malformed`, `signature_bad_key`); then the nonce is remembered per subject for `2 * skew` and a repeat is refused (`signature_replayed`). A nonce is remembered **only after** the signature verified. A reverse proxy must not rewrite the path (the target is part of the signature). Vectors: `vectors/signature.json` (positive cases with exact signatures, negative cases, replay).

## 6. Scope

```json
{
  "models": ["gpt-x"],
  "budget": {"tokens": 50000, "period_secs": 86400},
  "requests_per_minute": 10,
  "max_concurrency": 1,
  "routes": ["chat"],
  "allow_tools": false,
  "require_signature": false
}
```

`routes`, `allow_tools`, `require_signature` default to `["chat"]`, `false`, `false` when absent. `period_secs: null` = one budget for the grant's lifetime. The scope an approval is **pre-filled** with (the owner's decision; `Scope::approval_default` / `GrantScope.approvalDefault`): the model the guest asked for, 400 000 tokens over the grant's whole lifetime (`period_secs: null`, exposed as `APPROVAL_DEFAULT_PERIOD_SECS` / `approvalDefaultPeriodSecs`: nothing resets, so what is used stays used until the grant expires; the owner can still type a period), 60 requests per minute, concurrency 4, chat only, tools off, lifetime 7 days (`APPROVAL_DEFAULT_TTL_SECS`; the relay's own default when a decision names no `ttl_secs` stays 86 400). These are suggestions the owner can edit; they are not ceilings. An owner whose own ceilings are lower sees the suggestion lowered to them. The older minimal scope (`Scope::conservative`: 50 000 tokens per 24 h, 10 requests per minute, concurrency 1) remains as a library helper for tests and for clients that want the most cautious start.

**Limits** (`ScopeLimits`): `allowed_models` (the owner's *enabled* models; `null` on the relay = any), `max_models`, `max_budget_tokens`, `max_requests_per_minute`, `max_concurrency`, `min_ttl_secs`, `max_ttl_secs`, `allow_tools`. The owner side uses the owner's limits with `allowed_models` = enabled models; the relay uses its operator's limits. **Validation never clamps**; the first failing check, in this order, is the result: models (empty, too many, then per model in order: invalid id, duplicate, not enabled), budget (zero, over limit), period (0), requests per minute (zero, over), concurrency (zero, over), routes (empty, unknown), tools, ttl (too short, over). Error codes: `models_empty models_too_many model_invalid model_duplicate model_not_enabled budget_zero budget_over_limit period_invalid rpm_zero rpm_over_limit concurrency_zero concurrency_over_limit routes_empty route_unknown tools_not_permitted ttl_too_short ttl_over_limit`. A model id is 1 to 128 characters without whitespace or control characters. Vectors: `vectors/scope_validation.json`.

## 7. Metering

All times are unix seconds. Per grant: `used` (tokens in the current window), `total_tokens`, `total_requests`, the admission times of the last minute, and the reservations of running requests.

`admit(now, estimate)` checks in this order and returns the first failure: **concurrency** (`running >= max_concurrency` gives `too_many_concurrent`), **rate** (admitted requests with `t > now - 60`; `>= requests_per_minute` gives `rate_limited`, `retry_after = oldest + 60 - now`, at least 1), **budget** (`used_in_window + reserved + estimate > budget.tokens` gives `budget_exceeded`, `retry_after = window_end - now` for periodic budgets). Refused requests are not counted. On success the estimate is reserved and the time is recorded.

`finish(now, actual)` releases the reservation and adds the **actual** tokens (prompt + completion) to the window of `now` (the window index is recomputed first, so a request that spans a boundary is charged to the window it ended in). `abort` releases without charging (the request never reached the provider). Window: `index = floor((now - created_at) / period_secs)`, `0` for lifetime budgets; a new index resets `used`. `estimate_tokens(bytes) = ceil(bytes / 3)`. Request cost = `estimate_tokens(body_len) + (max_completion_tokens ?? max_tokens ?? assumed_max_tokens) * n`.

Actual usage: the provider's `usage` object if present (for streams the last `data:` line that has one); otherwise prompt = `estimate_tokens(prompt bytes)` and completion = `estimate_tokens(bytes of delta/message content, reasoning content and tool-call arguments)`. If a stream is cut, what was seen is charged. An owner agent may ask providers for stream usage by adding `stream_options.include_usage` (off by default; some clients do not expect the extra final chunk). Vectors: `vectors/metering.json`, `vectors/chat.json`.

## 8. State machines

Grant: `active <-> paused`; from any state `revoked` (owner) and `expired` (time) are final. Precedence when evaluating: revoked, then expired (`now >= expires_at`), then paused. Revoke and pause take effect at once, also for answers that are running (D21, below); an edit applies to the next request. Expiry cuts running answers at the moment it is noticed (the relay and the agent look at running answers at least every second).

**Running answers (D21).** When a grant stops being usable (revoked, paused, expired) while a job of it runs, both sides act without waiting for each other: the relay sends `job_cancel` to the owner agent and ends the guest's answer; the owner agent (which knows revoke/pause from the owner's own commands, and expiry from its clock) aborts the provider call and reports a `job_error` with the reason (section 10). The request is charged for what was served so far (the provider's `usage` if it had been reported, else the estimate from the text seen, section 7) on both the relay's and the agent's meter, and appears in the usage log with the HTTP status of the reason (401 revoked/expired, 403 paused). The cut job is gone for good: pausing and resuming quickly does not bring it back, a later request is a new job. A cut before the provider answered at all (nothing was delivered) is not charged. Budget exhaustion is not a cut reason: the reservation made at admission covers the request (D8), so a running answer may overshoot the budget by at most that one request.

Request: `pending` -> `approved` | `denied` | `cancelled` (guest) | `expired` (default 24 h). Only `pending` accepts a decision. `approved` carries the grant id; the token is handed out once (D2): `token_state` is `not_issued`, `issued` (this response), `already_delivered` or `lost`.

## 9. HTTP API of the relay

All bodies are JSON (UTF-8). Errors always look like OpenAI's: `{"error":{"message":"…","type":"ainum_error","code":"<code>"}}`; `Retry-After` is set on 429s where known. Request bodies are limited (default 1 MiB, `413`). Unauthenticated endpoints and failed logins are limited per client address.

### Guest side

| Endpoint | Auth | Purpose |
|----------|------|---------|
| `POST /v1/collab/owners/{owner_id}/requests` | pairing code in body | Body: `{pairing_code, guest_public_key, guest_name, note?, intended_use?, requested?: Scope}`. `202 {request_id, status, expires_at}`. Errors: `403 invalid_invite` (unknown owner and wrong code look the same), `422 scope_invalid` (requested scope beyond relay limits), `409 already_pending`, `429 owner_inbox_full / pairing_rate_limited`. Limits: name 64, note 500, intended_use 200 characters. |
| `GET /v1/collab/requests/{id}` | signature, subject `request:<id>` | `{request_id, status, grant?: GrantView, token?, token_state}`. The token appears exactly once. |
| `DELETE /v1/collab/requests/{id}` | same | Cancels a pending request. |
| `GET /v1/collab/grant` | bearer (+ signature if required) | The `GrantView` (scope, state, expiry, usage with `remaining_tokens`, `window_ends_at`) in any state, for "remaining budget / expiry" displays. |
| `GET /v1/models` | bearer (+ signature if required) | OpenAI list with the granted models only (`owned_by` = owner display name). |
| `POST /v1/chat/completions` | bearer (+ signature if required) | OpenAI chat completions (streaming or not), see below. |

`POST /v1/chat/completions`: the relay checks token, signature, grant state, route, model, tools, owner online (`503`), then reserves budget (`429`), then forwards the **exact body bytes** to the owner agent. The answer status and `Content-Type` come from the owner agent (only those two headers); the body is passed through chunk by chunk (`text/event-stream` is not buffered; `X-Accel-Buffering: no`, `Cache-Control: no-store`). If the owner agent stops mid-stream (it dropped, the provider broke off) the connection is aborted (the stream must not look complete). If the grant ends mid-stream (D21: revoked, paused, expired) a server-sent-events answer is ended in an orderly way instead: the relay holds back the unfinished tail of an SSE event, so that only whole events were sent, then sends one OpenAI-style error event and `[DONE]`, and closes the body normally:

```
data: {"error":{"message":"this access was revoked by the owner","type":"ainum_error","code":"grant_revoked"}}

data: [DONE]

```

`code` is `grant_revoked`, `grant_paused` or `grant_expired`. An answer that is not a stream (a JSON body cut in the middle) has no place for such an event and is aborted like any broken answer. If the grant ends before the first byte (head) was sent, the guest simply gets the usual `401`/`403` error of section 9. Timeouts (configurable): first byte 60 s (`504 owner_timeout`), idle 120 s. When the guest disconnects, the relay sends `job_cancel` and charges what was seen.

### Owner side (all signed, subject `owner:<id>`, header `X-Ainum-Owner`)

| Endpoint | Purpose |
|----------|---------|
| `POST /v1/collab/owners` | Register. Body `{public_key, display_name}`, header `X-Ainum-Registration` if the relay requires a code, signature with subject `register:<public_key>`. `201 {owner_id, pairing_code, protocol}`. The pairing code is shown once. Errors: `403 registration_code_invalid / owners_full`, `409 already_registered`. |
| `GET /v1/collab/owner/ws` | WebSocket upgrade (signed like any GET, empty body). Section 10. |
| `GET /v1/collab/owner/requests` | `{requests: [AccessRequestView]}`, pending only (after a reconnect). |
| `POST /v1/collab/owner/requests/{id}/decision` | Body `{decision: "approve"|"deny"|"block", scope?, ttl_secs?}`. Approve needs `scope` (`400 scope_missing`), validated against the relay's limits (`422 scope_invalid`), default ttl 86400. Answers the `GrantView` (without the token). Deny/block: `{request_id, status: "denied"}`; block also refuses the guest key in future. `409 request_not_pending`. |
| `GET /v1/collab/owner/grants` | `{grants: [GrantView]}` including ended ones within retention. |
| `POST /v1/collab/owner/grants/{id}/update` | Body `{paused?, scope?, ttl_secs?}` (`ttl_secs` counted from now). `409 grant_final` for ended grants. |
| `POST /v1/collab/owner/grants/{id}/revoke` | Revokes; the `GrantView`. |
| `GET /v1/collab/owner/grants/{id}/usage?limit=N` | `{entries: [{time, model, prompt_tokens, completion_tokens, status}]}`, newest first. No content. |
| `POST /v1/collab/owner/pairing-code` | New code, `{pairing_code}`; the old one stops working. |
| `DELETE /v1/collab/owner` | Removes the owner: all grants revoked, pending requests cancelled. |

Misc: `GET /healthz` and `GET /v1/collab/health` give `{ok, protocol, public_url}`.

After `approve` the owner client must hand the grant to its agent (`add_grant`, built from the `GrantView`); the agent refuses a grant that is outside the owner's own limits. If the owner agent has no record of a grant, it refuses its jobs (`403 unknown_grant`).

### Error codes (summary)

`401`: `missing_token invalid_token grant_revoked grant_expired signature_required signature_invalid signature_replayed signature_timestamp signature_nonce_invalid signature_malformed signature_bad_key owner_missing unknown_owner`.
`403`: `grant_paused model_not_granted route_not_granted tools_not_allowed invalid_invite registration_code_invalid owners_full unknown_grant model_not_enabled`.
`400`: `invalid_body model_missing field_invalid bad_public_key scope_missing`. `404`: `unknown_request unknown_grant not_found`. `409`: `already_pending request_not_pending grant_final already_registered too_many_grants`. `413`. `422`: `scope_invalid` (message names the scope error code).
`429`: `rate_limited budget_exceeded too_many_concurrent ip_rate_limited pairing_rate_limited owner_inbox_full`.
`502`: `upstream_auth_failed upstream_unreachable upstream_interrupted owner_protocol_error`. `503`: `owner_unavailable owner_key_missing`. `504`: `owner_timeout`.

## 10. The owner socket

The agent opens `GET /v1/collab/owner/ws` (outbound, signed) and keeps it. One socket per owner; a new connection replaces the old one. All messages are JSON text frames with a `type` field. The relay sends WebSocket pings (default every 30 s) and drops a socket that stays silent for three intervals; clients should answer pings (libraries do) and reconnect with back-off.

Relay to agent:

```json
{"type":"hello","protocol":1,"owner_id":"own_…"}
{"type":"request_pending","request":{"request_id","status","created_at","expires_at","guest_name","guest_fingerprint","guest_public_key","note","intended_use","requested"}}
{"type":"request_updated","request_id":"req_…","status":"cancelled"}
{"type":"job","job_id":"job_…","grant_id":"grt_…","method":"POST","path":"/v1/chat/completions","body_b64":"<standard base64 of the exact body>","sig":{"timestamp":1,"nonce":"…","signature":"…"} }
{"type":"job_cancel","job_id":"job_…"}
```

After connecting the relay sends `hello` and one `request_pending` per open request. `sig` is `null` when the guest sent no signature headers.

Agent to relay (for each job, either one `job_error`, or `job_head`, any number of `job_chunk`, then `job_end`):

```json
{"type":"job_head","job_id":"…","status":200,"content_type":"text/event-stream"}
{"type":"job_chunk","job_id":"…","data_b64":"<standard base64 of raw bytes>"}
{"type":"job_end","job_id":"…","usage":{"prompt_tokens":11,"completion_tokens":5}}
{"type":"job_error","job_id":"…","status":429,"code":"budget_exceeded","message":"…"}
```

A `job_error` after `job_head` is the owner agent's way to end a running job for a reason of its own: with `code` `grant_revoked`, `grant_paused`, `grant_expired` (or `budget_exceeded`) the relay ends an SSE answer in the orderly way described in section 9; with any other code (for example `upstream_interrupted`) it aborts the guest's connection. No new frame type is needed for D21; `job_cancel` (relay to agent) means "the guest or the relay stopped waiting: drop the provider call, send nothing more".

The relay ignores frames of jobs it does not know or that belong to another owner. Messages are limited (default 4 MiB). A job that gets no frame for the idle timeout is cancelled.

## 11. Owner agent rules

For every `job` the agent, **before** it touches the key:

1. `method == POST` and `path == /v1/chat/completions`, body size within its limit, body is a JSON object with a string `model`.
2. The grant id is one the owner approved and the agent recorded (`403 unknown_grant`).
3. If the grant's scope requires signatures: `sig` must be present and valid for the guest key of the **agent's own record** of the grant, subject `grant:<grant_id>`, method, path, and the SHA-256 of the body **the agent received** (so a relay cannot change the body); timestamp window and nonce replay as in section 5.
4. The model is currently enabled by the owner (`403 model_not_enabled`) and granted (`403 model_not_granted`); tools are used only if allowed.
5. The agent's own meter admits the request (section 7): state (revoked, expired, paused), concurrency, rate, budget.
6. Only then it looks up the key for the model's provider in the owner's secret store, calls the provider, and streams the answer back.

Mapping and hygiene: provider `401/403/407` becomes `502 upstream_auth_failed` (no body). Other non-2xx statuses pass with the body cut to 16 KiB and scrubbed of the key (all encodings). The key is handed to the HTTP call only; it is never put into a frame, a log line, an error text or the agent's saved state. The agent's saved state is the list of grants with meters (no key, no token). On `job_cancel` the agent stops the provider call and charges what was used. The same happens, at once, when the owner revokes or pauses a grant (`apply_update` / `revoke`) or when the grant expires: every running job of that grant is cut (the provider connection is closed, no further byte is forwarded, even one that is already waiting), the used tokens are charged to the grant's meter, and the job ends with one `job_error` (`grant_revoked` 401, `grant_expired` 401 or `grant_paused` 403) instead of `job_end`. A job that is still waiting for the provider's first byte ends with that `job_error` and no `job_head`. The agent checks running jobs against its clock at least four times a second. The upstream HTTP client must apply the same destination checks as the rest of the application (https, no private addresses unless the owner allowed them).

Owner-side operations (UI): approve (validate against the owner's limits first: allowed models = enabled models, caps), deny, block, pause/resume, edit, revoke, rotate pairing code, show usage. Never show the real key after entry. Show the guest's name and **fingerprint** on the approval card, say that prompts are not logged, and that the relay can see traffic in transit.

## 12. Guest client behaviour

1. Create an Ed25519 key pair; keep the seed in the secret store. Take owner id + pairing code (+ relay URL) from the invite.
2. `POST /v1/collab/owners/{owner_id}/requests`, then poll `GET /v1/collab/requests/{id}` (signed) every few seconds until the status is not `pending`.
3. On `approved` with `token_state: "issued"` store the token **immediately** in the secret store (it is never shown again); with `lost`, ask again.
4. Configure a read-only provider "Shared by <owner>": base URL = relay URL + `/v1`, bearer = token, **no key field**, models from `GET /v1/models`; show remaining budget, window end and expiry from `GET /v1/collab/grant`.
5. If the grant requires signatures, add the three signature headers to every call (subject `grant:<grant_id>`, target `/v1/chat/completions` or `/v1/models`, body = the exact bytes sent).
6. Map errors for the user: `401` (token no longer valid: revoked/expired), `403 grant_paused`, `429` (use `Retry-After`), `503 owner_unavailable` ("the owner is offline").

## 13. Threat model

Assets: the owner's API key and quota; the content of prompts and answers; the owner's and guest's identities; availability.

Attackers: a stranger on the internet; a guest (malicious or with a stolen token); another owner; a network observer without TLS; a curious or compromised relay operator; a compromised guest device.

| Property | Mechanism | Status |
|----------|-----------|--------|
| The API key never reaches the relay (frames, owner HTTP calls, snapshot, logs, guest answers), also when a provider echoes it | key only in the agent's upstream call; error bodies scrubbed (plain, base64, URL, hex …); frames carry only provider answers | **Tested**: `relay/tests/flow.rs::no_api_key_or_token_ever_reaches_the_relay_side` (everything the agent sent, the owner client's HTTP bodies, the snapshot file, the log, every guest-visible answer, three encodings of the fake key); `rust/tests/collab_agent.rs::provider_that_echoes_the_key_is_scrubbed`, `provider_auth_failure_is_not_shown_as_guest_auth_failure`, `streams_answer_meters_actual_usage_and_never_emits_the_key` |
| Tokens are stored hashed and never logged; the pairing code is stored hashed; no prompt text in snapshot, log or usage log | hash-only storage, log scrubber, usage entries without content | **Tested** (same test; `crypto::tests::redaction_removes_tokens_and_bearer`, `vectors/tokens.json`) |
| Stolen token alone is useless for grants that require signatures | Ed25519 signature bound to method, target, time, nonce, body, grant | **Tested**: `signature_required_grant`, `collab_agent::signed_grant_attacks` (missing, wrong key, tampered body, stale, other grant, replay) |
| Replay of signed requests | timestamp window + per-subject nonce cache | **Tested** (relay and agent, owner and guest calls: `owner_endpoints_need_the_owners_signature`) |
| Revoke, pause, edit, expiry on the next request; scope narrowing | checked on every request | **Tested**: `request_approve_chat_stream_revoke`, `pause_resume_edit_and_expiry`, `deregister_revokes_everything` |
| Revoke, pause and expiry stop a running answer at once, with a clear end, and book the usage so far (D21) | relay and agent cut the job; error event + `[DONE]`; provider call dropped | **Tested**: `relay/tests/stream_stop.rs` (revoke, pause then resume, expiry, agent-only cut, cut inside an event, cut JSON body, cut before the first byte), `rust/tests/collab_agent.rs::revoke_stops_a_running_answer_*` and siblings, `cli/tests/share_e2e.rs::pause_and_revoke_stop_an_answer_that_is_already_streaming`, Dart `owner_agent_test.dart` group D21 |
| Over-limit rejected, not clamped; model/tools/route; budget, rpm, concurrency | `scope::validate`, `Meter`, `GrantRuntime::admit` | **Tested** with vectors and end to end: `limits_budget_rpm_tools_model_and_body`, `budget_runs_out_from_real_usage`, `concurrency_limit_and_guest_disconnect_releases_the_slot`, `limits_are_checked_at_request_time_and_at_approval` |
| A relay cannot make the agent serve what the owner did not approve | the agent's own grant table, limits, meter and signature check | **Tested** at agent level: `unknown_grant_never_reaches_the_upstream`, `add_grant_refuses_what_the_owner_would_not_approve`, `over_budget_is_rejected_not_clamped` |
| Owner offline gives 503; a cut owner stream does not look complete | `owner_unavailable`; aborted connection | **Tested**: `owner_offline_gives_503_and_back_online_works`, `owner_dropping_mid_stream_cuts_the_guest_stream` |
| Owners cannot act on each other's requests; strangers cannot cancel requests | signature by the owning key; 404 for foreign ids | **Tested**: `owner_endpoints_need_the_owners_signature`, `pairing_deny_block_and_inbox_limits` |
| Invite guessing and inbox spam | pairing code hash, per-owner failure throttle, per-address limit, inbox cap, one pending request per key | **Tested** (`pairing_deny_block_and_inbox_limits`, `registration_code_owner_limit_ip_limit_and_pairing_rotation`) |
| State survives restart without keeping a clear token | snapshot with hashes; uncollected token becomes `lost` | **Tested**: `state_survives_a_restart_but_an_uncollected_token_does_not` |

**Not mitigated or not verified (read before trusting this in production):**

1. **Transport security is not provided by the relay.** Without TLS, tokens, prompts and signatures are readable and modifiable on the path. Not testable here.
2. **The relay sees all prompts and answers in transit** (by design). A malicious relay operator can read, log or alter them (altering answers is possible even with signatures: signatures protect requests, not responses). End-to-end encryption is **not implemented** (section 14).
3. **Grants that do not require signatures** (the default) trust the relay to authenticate guests: a compromised relay can fabricate jobs for any such grant, limited by the agent's own budget, rate, model and expiry limits. Likewise, the relay sees the clear token when it hands it out (D2) and whoever holds a token without a signature requirement is the guest.
4. A **stolen guest device** has both token and key; only revoke helps.
5. **Budgets are estimates.** Actual usage can exceed the reservation; stream usage is only exact if the provider reports it; a guest cannot be prevented from overshooting by one request. Owners should set budgets with margin. The usage numbers come from the owner agent and are trusted by the relay.
6. **Resource exhaustion is only partly covered.** Covered: body size, per-address rates, per-owner inbox, per-grant concurrency, timeouts. Not covered: a global cap on concurrent streams, memory growth under a very large number of grants/requests (bounded by `max_owners`, `max_grants_per_owner`, pending caps, sweeps), a slow guest stalling the other jobs of the same owner socket for up to the idle timeout (head-of-line blocking), many sockets from a single address.
7. **Replay cache is in memory**: after a relay restart, a signed request captured less than one window (default 300 s) earlier can be replayed once. The agent keeps its own cache, but it too resets on restart.
8. **Client address handling** behind a reverse proxy depends on `--trusted-proxy-header`; a wrong setting lets clients choose their own address (rate-limit bypass) or puts everyone behind the proxy's address.
9. **Prompt content in relay memory** while a job runs can reach swap or core dumps; not addressed.
10. **Abuse of the owner's account by guest content** (policy violations, prompt injection into the owner's tools) is out of scope; tools are off by default.
11. **Pairing codes** have about 50 bits; they are throttled but not a credential. Anyone with the invite can file requests; the owner approves each one and sees the fingerprint, which only helps if the owner verifies it out of band.
12. The Ed25519 and SHA-256 implementations are from the `ed25519-dalek` 3.0 and `sha2` 0.11 crates; no independent audit or fuzzing was done. Timing behaviour of the token lookup (hash map keyed by SHA-256) was not analysed.
13. Single process, in-memory state: no clustering, a crash loses everything since the last snapshot (default every 60 s). File mode 0600 is applied on Unix only.
14. Real providers were not used; the upstream is a fake in all tests. Streaming through a TLS reverse proxy (buffering settings) was not tested.

## 14. Extension: end-to-end encryption guest to owner (not part of v1)

Goal: the relay forwards ciphertext only. Sketch: the guest and the owner agent each hold an X25519 key (the owner publishes its key in its registration, signed by its Ed25519 key); per request the guest sends an ephemeral X25519 public key, both derive a key with HKDF-SHA-256 over the shared secret and the grant id, the request body and each response chunk are sealed with ChaCha20-Poly1305 (nonce = counter, associated data = grant id, job id, direction, counter). Because a stock OpenAI-style client sends plain JSON, this needs a small guest-side shim (a local OpenAI-compatible endpoint on the guest's machine that encrypts before calling the relay) and the relay could then no longer read `model`, `stream` or `max_tokens`, so these would have to move into an authenticated envelope header and budget checks would rely on the agent. This was left out of v1 as it is not required and would double the surface to audit.

## 15. Test vectors (`vectors/`)

| File | Content | Used by |
|------|---------|---------|
| `tokens.json` | token from bytes and its hash, `looks_like_token`, pairing code normalization and hash, key fingerprints (from seeds), log redaction | `rust/tests/collab_vectors.rs::token_vectors` |
| `signature.json` | Ed25519 seed/public key, base strings and exact signatures, negative cases (tamper, subject, method, target, window edges, nonce, encoding), replay | `signature_vectors` |
| `scope_validation.json` | limits and accept/reject cases with the expected first error | `scope_validation_vectors` |
| `metering.json` | `estimate_tokens`, request cost, admit/finish/abort/view scenarios (budget, rpm sliding window, concurrency, periodic windows, overshoot) | `metering_vectors` |
| `chat.json` | what is read from a chat request (model, stream, tools, max tokens, n), usage taken from plain and SSE responses | `chat_vectors` |

A port passes when it reproduces every `expect` of these files. The signature vectors were generated with an independent Ed25519 implementation (Python `cryptography`) and match the Rust output byte for byte.

## 16. What a Dart port must implement

Guest (GUI/CLI): key pair + secret store; invite parsing (owner id, pairing code, relay URL); the request/poll/cancel calls; token storage; the "shared" provider entry (base URL, bearer, model list, no key); optional signing; the grant view (remaining budget, window end, expiry); the error mapping of section 12.

Owner (GUI/CLI): registration and key storage; the owner socket with reconnect; the inbox (fingerprint, note, intended use, requested scope); approval with a scope form validated against the owner's limits (enabled models only); deny/block; grants page (usage, pause, edit, revoke); and the **owner agent** of section 11 with: grant table + meters (persisted without secrets), signature verification, the provider call with the key from the secret store, scrubbing, usage accounting, cancel handling. Everything in `rust/src/collab/` maps one to one: `crypto` (tokens, ids, signing), `scope` (validation), `meter` + `grant` (admission), `chat` (request parsing, usage tracking), `protocol` (wire types), `owner_agent`, `client` (request builders).

## 17. Versioning

`hello.protocol` and `RegisterOwnerResponse.protocol` carry the protocol number (1). The signature base string starts with `AINUM-SIG-V1`; an incompatible change uses a new version line. Unknown JSON fields must be ignored by readers; unknown frame types must be ignored by both sides.
