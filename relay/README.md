# ainum-relay

A small server that lets one person (the **owner**) share model access with another (the **guest**) **without giving away the API key**.

* The guest asks for access, the owner approves with limits (models, token budget, requests per minute, expiry).
* The guest then uses a normal OpenAI-compatible endpoint (`POST /v1/chat/completions`, `GET /v1/models`) with a token.
* The request is forwarded to the owner's own AInum, which adds the real key locally, calls the provider and streams the answer back.
  **The key never reaches the relay.**

The relay is only a meeting point. It keeps no keys and no prompt text. It does see prompts and answers while they pass through, so run
it yourself or pick one you trust, and always use TLS (below). The full protocol, decisions and threat model are in
[`spec/collab/README.md`](../spec/collab/README.md).

## Run

```sh
cargo build --release -p ainum-relay
./target/release/ainum-relay --listen 0.0.0.0:8787 --public-url https://relay.example.org --state-file /var/lib/ainum-relay/state.json
```

`ainum relay [options]` runs the same relay inside the `ainum` launcher (it is linked in; there is no second program to install) with the same options and environment variables. The relay ships with the AInum apps' sharing commands: owners use `ainum share owner ...` (or `/share` in the full-screen UI) and guests use `ainum share join <invite>`, see [`cli/README.md`](../cli/README.md).

Every option can also be given as an environment variable (`AINUM_RELAY_LISTEN`, `AINUM_RELAY_STATE_FILE`, ...); see `ainum-relay --help`.

| Option | Meaning | Default |
|--------|---------|---------|
| `--listen` | address to listen on | `127.0.0.1:8787` |
| `--public-url` | URL guests use (informational) | none |
| `--state-file` | JSON snapshot of owners, requests and grants (token hashes, counters; never keys, tokens or prompts). Without it everything is lost on restart | memory only |
| `--max-owners` | how many owners may register | 100 |
| `--registration-code` | if set, owners must present it to register (give it to friends) | open |
| `--ip-rate-per-minute` | per client address, for open endpoints and failed logins | 60 |
| `--trusted-proxy-header` | header with the client address behind a reverse proxy, for example `X-Forwarded-For` | none |
| `--max-grant-ttl-secs`, `--max-budget-tokens`, `--max-requests-per-minute`, `--max-concurrency` | ceilings for what an owner may grant | 30 days, 10 000 000, 600, 16 |
| `--max-body-bytes`, `--max-pending-per-owner`, `--max-grants-per-owner`, `--job-first-byte-timeout-secs`, `--job-idle-timeout-secs`, ... | more limits | see `--help` |
| `-v` | log events (ids only, never keys, tokens or prompts) to stderr | off |

There is no admin interface or admin password: owners manage their own grants from their own AInum.

## TLS

The relay speaks plain HTTP and WebSocket. **Put it behind a reverse proxy that terminates TLS** and make sure the proxy

* does not rewrite paths (request signatures cover the path),
* does not buffer streamed answers (nginx: `proxy_buffering off;`), and allows WebSocket upgrades on `/v1/collab/owner/ws`,
* sets a long read timeout for streams, and passes the client address in a header you give to `--trusted-proxy-header`
  (the **last** entry of the header is used, so configure the proxy to append the real address).

Example (nginx):

```nginx
location / {
    proxy_pass http://127.0.0.1:8787;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header X-Forwarded-For $remote_addr;
    proxy_buffering off;
    proxy_read_timeout 300s;
}
```

Without TLS, tokens, prompts and answers can be read on the network.

## Use as a library

```rust
let mut cfg = relay::RelayConfig::default();
cfg.listen = "127.0.0.1:8787".parse().unwrap();
relay::serve(cfg).await?; // runs until Ctrl-C
```

`ainum` does exactly this (`ainum relay` builds the config from the flags above and calls `serve`). The command line parser (`Args`) of the stand-alone program is private to that crate, so `ainum` repeats the flag list; if you change a flag here, change `ainum/src/relay.rs` too (a test compares the environment variable names).

`relay::start(cfg, clock)` runs it in the background and returns the bound address (used by the tests).

## Tests

```sh
cargo test -p ainum-relay
```

The integration tests start the relay on an ephemeral port with a fake owner agent over a real WebSocket and a fake provider, and run
request, approval, streamed chat, revoke, expiry, budget, owner-offline and restart scenarios, and the cut of an answer that is already streaming when the owner revokes or pauses (`tests/stream_stop.rs`). They also check that the fake API key
never appears in anything the relay receives, stores, logs or answers.
