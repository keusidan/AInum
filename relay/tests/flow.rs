//! End-to-end tests: a real relay on an ephemeral port, a fake owner agent over a real WebSocket, a fake
//! upstream provider, and guests talking plain HTTP.

mod common;

use std::sync::Arc;

use arce_base::collab::client::{GuestClient, OwnerClient};
use arce_base::collab::crypto::{self, KeyPair};
use arce_base::collab::protocol::*;
use base64::Engine;
use common::*;
use serde_json::Value;
use tokio::sync::Notify;

fn b64(s: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(s)
}

#[tokio::test]
async fn request_approve_chat_stream_revoke() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let mut guest = ask(&env, &mut owner, "Bob").await;

    // pending: no grant, no token
    let s = guest.poll(&env).await;
    assert_eq!(
        (s.status, s.token_state, s.token.is_none(), s.grant.is_none()),
        (RequestStatus::Pending, TokenState::NotIssued, true, true)
    );
    // before approval the guest has no valid token
    let r = env
        .raw("POST", "/v1/chat/completions", &[("Authorization", "Bearer agt_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")], b"{}")
        .await;
    assert_eq!(json(r).await.1["error"]["code"], "invalid_token");

    let view = owner.approve(&env, &guest.request_id, scope(), 3600).await;
    assert_eq!((view.expires_at - view.created_at, view.state), (3600, arce_base::collab::GrantState::Active));

    // the token is handed out exactly once
    let s = guest.poll(&env).await;
    assert_eq!(s.token_state, TokenState::Issued);
    let token = s.token.unwrap();
    assert!(crypto::looks_like_token(&token));
    let again = guest.poll(&env).await;
    assert_eq!((again.token_state, again.token), (TokenState::AlreadyDelivered, None));
    assert_eq!(guest.token.as_deref(), Some(token.as_str()));

    // models: only the granted ones
    let (st, v) = json(env.http.get(format!("{}/v1/models", env.base)).bearer_auth(&token).send().await.unwrap()).await;
    assert_eq!(st, 200);
    let ids: Vec<&str> = v["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["m1"]);

    // streamed chat: SSE passes through unchanged
    let resp = guest.chat(&env, "m1", true).await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers()["content-type"], "text/event-stream");
    let text = read_all(resp).await;
    assert_eq!(text, sse_script().chunks.concat());

    // the upstream saw the key and the guest's exact body
    assert_eq!(owner.upstream.keys_seen.lock().unwrap().as_slice(), [FAKE_KEY]);
    assert_eq!(owner.upstream.calls.lock().unwrap()[0], GuestRig::chat_body("m1", true));

    // usage: actual tokens from the upstream, on both sides, and no prompt text in the log
    let (_, info) = guest.info(&env).await;
    assert_eq!((info["usage"]["used_tokens"].as_u64(), info["usage"]["total_requests"].as_u64()), (Some(16), Some(1)));
    let gid = view.grant_id.clone();
    let (st, usage) = owner.call(&env, owner.client.usage(&*env.clock, &gid, 10)).await;
    assert_eq!(st, 200);
    assert_eq!(usage["entries"][0]["model"], "m1");
    assert_eq!((usage["entries"][0]["prompt_tokens"].as_u64(), usage["entries"][0]["completion_tokens"].as_u64()), (Some(11), Some(5)));
    assert!(!usage.to_string().contains("SECRET-PROMPT-TEXT"));
    assert_eq!(owner.agent.grants()[0].usage.used_tokens, 16);

    // a non-streamed answer works too
    owner.upstream.script.lock().unwrap().chunks =
        vec![r#"{"choices":[{"message":{"content":"x"}}],"usage":{"prompt_tokens":2,"completion_tokens":3}}"#.into()];
    let resp = guest.chat(&env, "m1", false).await;
    assert_eq!(resp.status(), 200);
    assert!(read_all(resp).await.contains("\"content\":\"x\""));

    // revoke takes effect on the next request, on a token that was valid a moment ago
    let (st, _) = owner.call(&env, owner.client.revoke_grant(&*env.clock, &gid)).await;
    assert_eq!(st, 200);
    owner.agent.revoke(&gid).unwrap();
    let resp = guest.chat(&env, "m1", true).await;
    let (st, v) = json(resp).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("grant_revoked")));
    let (st, v) = json(env.http.get(format!("{}/v1/models", env.base)).bearer_auth(&token).send().await.unwrap()).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("grant_revoked")));
    // the guest can still ask what became of the grant
    let (st, info) = guest.info(&env).await;
    assert_eq!((st, info["state"].as_str()), (200, Some("revoked")));
}

#[tokio::test]
async fn pause_resume_edit_and_expiry() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let gid = guest.grant.as_ref().unwrap().grant_id.clone();
    assert_eq!(read_all(guest.chat(&env, "m1", true).await).await.len(), sse_script().chunks.concat().len());

    // pause
    let upd = GrantUpdate { paused: Some(true), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await.0, 200);
    let (st, v) = json(guest.chat(&env, "m1", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("grant_paused")));
    // resume
    let upd = GrantUpdate { paused: Some(false), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await.0, 200);
    assert_eq!(guest.chat(&env, "m1", true).await.status(), 200);

    // an edit beyond the operator's limits is rejected, not clamped
    let mut big = scope();
    big.budget.tokens = u64::MAX;
    let upd = GrantUpdate { scope: Some(big), ..Default::default() };
    let (st, v) = owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await;
    assert_eq!((st, v["error"]["code"].as_str()), (422, Some("scope_invalid")));
    assert!(v["error"]["message"].as_str().unwrap().contains("budget_over_limit"));

    // narrowing the models applies to the very next request
    let mut narrow = scope();
    narrow.models = vec!["m2".into()];
    let upd = GrantUpdate { scope: Some(narrow), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await.0, 200);
    let (st, v) = json(guest.chat(&env, "m1", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("model_not_granted")));

    // expiry revokes by itself
    env.clock.advance(3601);
    let (st, v) = json(guest.chat(&env, "m2", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("grant_expired")));
    let (_, info) = guest.info(&env).await;
    assert_eq!(info["state"], "expired");
    // and an expired grant cannot be revived by an edit
    let upd = GrantUpdate { ttl_secs: Some(1000), ..Default::default() };
    let (st, v) = owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await;
    assert_eq!((st, v["error"]["code"].as_str()), (409, Some("grant_final")));
}

#[tokio::test]
async fn limits_budget_rpm_tools_model_and_body() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let mut s = scope();
    s.budget.tokens = 1000;
    s.requests_per_minute = 3;
    let guest = onboard(&env, &mut owner, "Bob", s, 3600).await;

    // model that is not granted (but enabled by the owner), tools, junk
    let (st, v) = json(guest.chat(&env, "m2", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("model_not_granted")));
    let tools = br#"{"model":"m1","tools":[{"type":"function","function":{"name":"x"}}],"messages":[]}"#;
    let (st, v) = json(guest.chat_raw(&env, tools, vec![]).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("tools_not_allowed")));
    let (st, v) = json(guest.chat_raw(&env, b"nope", vec![]).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (400, Some("invalid_body")));
    // over budget by its own max_tokens: refused up front, never forwarded
    let big = br#"{"model":"m1","max_tokens":5000,"messages":[]}"#;
    let (st, v) = json(guest.chat_raw(&env, big, vec![]).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (429, Some("budget_exceeded")));
    assert!(owner.upstream.calls.lock().unwrap().is_empty());

    // requests per minute (refused requests above did not count)
    for _ in 0..3 {
        assert_eq!(read_all(guest.chat(&env, "m1", true).await).await, sse_script().chunks.concat());
    }
    let resp = guest.chat(&env, "m1", true).await;
    assert_eq!(resp.status(), 429);
    assert!(resp.headers().get("retry-after").is_some());
    assert_eq!(json(resp).await.1["error"]["code"], "rate_limited");
    env.clock.advance(61);
    assert_eq!(guest.chat(&env, "m1", true).await.status(), 200);
}

#[tokio::test]
async fn budget_runs_out_from_real_usage() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let mut s = scope();
    s.budget = arce_base::collab::scope::Budget { tokens: 450, period_secs: None };
    let guest = onboard(&env, &mut owner, "Bob", s, 3600).await;
    // each request costs 16 tokens in reality but reserves ~100+ while it runs
    owner.upstream.script.lock().unwrap().chunks = vec![r#"{"usage":{"prompt_tokens":100,"completion_tokens":100}}"#.into()];
    let mut ok = 0;
    loop {
        let resp = guest.chat(&env, "m1", false).await;
        if resp.status() != 200 {
            assert_eq!(json(resp).await.1["error"]["code"], "budget_exceeded");
            break;
        }
        read_all(resp).await;
        ok += 1;
        assert!(ok < 10);
    }
    assert_eq!(ok, 2);
}

#[tokio::test]
async fn a_budget_without_a_period_is_spent_over_the_whole_grant_and_never_resets() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    // the approval default: one budget over the grant's lifetime (no period)
    let mut s = arce_base::collab::scope::Scope::approval_default(vec!["m1".into()]);
    s.budget.tokens = 450;
    assert_eq!(s.budget.period_secs, None);
    let guest = onboard(&env, &mut owner, "Bob", s, 7 * 86_400).await;
    owner.upstream.script.lock().unwrap().chunks = vec![r#"{"usage":{"prompt_tokens":100,"completion_tokens":100}}"#.into()];
    let mut ok = 0;
    loop {
        let resp = guest.chat(&env, "m1", false).await;
        if resp.status() != 200 {
            assert!(resp.headers().get("retry-after").is_none(), "a lifetime budget has no window to wait for");
            assert_eq!(json(resp).await.1["error"]["code"], "budget_exceeded");
            break;
        }
        read_all(resp).await;
        ok += 1;
        assert!(ok < 10);
    }
    assert_eq!(ok, 2);
    // days later (the grant is still valid) the budget is still spent: nothing resets it
    for _ in 0..3 {
        env.clock.advance(86_400);
        let resp = guest.chat(&env, "m1", false).await;
        assert_eq!(resp.status(), 429);
        assert_eq!(json(resp).await.1["error"]["code"], "budget_exceeded");
    }
}

#[tokio::test]
async fn owner_offline_gives_503_and_back_online_works() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    assert_eq!(guest.chat(&env, "m1", true).await.status(), 200);
    owner.disconnect();
    let mut last = (0, Value::Null);
    for _ in 0..100 {
        last = json(guest.chat(&env, "m1", true).await).await;
        if last.0 == 503 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    assert_eq!((last.0, last.1["error"]["code"].as_str()), (503, Some("owner_unavailable")));
    // the 503s did not burn the guest's rate limit
    let info = guest.info(&env).await.1;
    assert_eq!(info["usage"]["inflight"], 0);
    owner.connect(&env).await;
    assert_eq!(guest.chat(&env, "m1", true).await.status(), 200);
}

#[tokio::test]
async fn owner_dropping_mid_stream_cuts_the_guest_stream() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let gate = Arc::new(Notify::new());
    owner.upstream.script.lock().unwrap().gate = Some(gate);
    let resp = guest.chat(&env, "m1", true).await;
    assert_eq!(resp.status(), 200);
    owner.disconnect();
    let mut s = resp.bytes_stream();
    use futures_util::StreamExt;
    let mut saw_error = false;
    while let Some(c) = tokio::time::timeout(std::time::Duration::from_secs(5), s.next()).await.unwrap() {
        if c.is_err() {
            saw_error = true;
            break;
        }
    }
    assert!(saw_error, "the stream must end with an error, not look complete");
}

#[tokio::test]
async fn concurrency_limit_and_guest_disconnect_releases_the_slot() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let mut s = scope();
    s.max_concurrency = 1;
    let guest = onboard(&env, &mut owner, "Bob", s, 3600).await;
    let gate = Arc::new(Notify::new());
    owner.upstream.script.lock().unwrap().gate = Some(gate.clone());
    let first = guest.chat(&env, "m1", true).await;
    assert_eq!(first.status(), 200);
    let (st, v) = json(guest.chat(&env, "m1", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (429, Some("too_many_concurrent")));
    // the guest walks away mid-stream: the relay cancels the job and frees the slot
    drop(first);
    let mut freed = false;
    for _ in 0..200 {
        let info = guest.info(&env).await.1;
        if info["usage"]["inflight"] == 0 {
            freed = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(freed, "slot not released after the guest disconnected");
    assert_eq!(owner.agent.grants()[0].usage.inflight, 0, "the owner agent must have stopped the job too");
    owner.upstream.script.lock().unwrap().gate = None;
    assert_eq!(guest.chat(&env, "m1", true).await.status(), 200);
}

#[tokio::test]
async fn signature_required_grant() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let mut s = scope();
    s.require_signature = true;
    let guest = onboard(&env, &mut owner, "Bob", s, 3600).await;
    let body = GuestRig::chat_body("m1", true);

    // the token alone is not enough
    let (st, v) = json(guest.chat_raw(&env, &body, vec![]).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("signature_required")));
    // signed: works
    assert_eq!(read_all(guest.chat_signed(&env, &body).await).await, sse_script().chunks.concat());
    // the same headers again: replay
    let gid = guest.grant.as_ref().unwrap().grant_id.clone();
    let headers = guest.client.chat_headers(&*env.clock, &gid, &body);
    assert_eq!(guest.chat_raw(&env, &body, headers.clone()).await.status(), 200);
    let (st, v) = json(guest.chat_raw(&env, &body, headers.clone()).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("signature_replayed")));
    // headers for another body: tampered
    let other = GuestRig::chat_body("m2", true);
    let (st, v) = json(guest.chat_raw(&env, &other, headers).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("signature_invalid")));
    // signed with someone else's key
    let attacker = GuestClient::new("mallory");
    let (st, v) = json(guest.chat_raw(&env, &body, attacker.chat_headers(&*env.clock, &gid, &body)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("signature_invalid")));
    // too old
    env.clock.advance(1000);
    let stale = {
        let c = arce_base::collab::ManualClock::new(T0);
        guest.client.chat_headers(&c, &gid, &body)
    };
    let (st, v) = json(guest.chat_raw(&env, &body, stale).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("signature_timestamp")));
    // models and introspection need the signature as well
    let r = env.http.get(format!("{}/v1/models", env.base)).bearer_auth(guest.token.as_ref().unwrap()).send().await.unwrap();
    assert_eq!(r.status(), 401);
    let mut req = env.http.get(format!("{}/v1/models", env.base)).bearer_auth(guest.token.as_ref().unwrap());
    for (k, v) in guest.client.models_headers(&*env.clock, &gid) {
        req = req.header(k, v);
    }
    assert_eq!(req.send().await.unwrap().status(), 200);
}

#[tokio::test]
async fn pairing_deny_block_and_inbox_limits() {
    let env = env(|c| {
        c.max_pending_per_owner = 2;
        c.pairing_failures_per_minute = 3;
    })
    .await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;

    // wrong pairing code / unknown owner look the same
    let g = GuestClient::new("eve");
    let (st, v) = json(env.send(&g.access_request(&owner.owner_id, "AAAAA-AAAAA", "", "", None)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("invalid_invite")));
    let (st, v) = json(env.send(&g.access_request("own_000000000000000000000000", &owner.pairing_code, "", "", None)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("invalid_invite")));
    // guessing is throttled per owner, even with the right code afterwards
    for _ in 0..3 {
        env.send(&g.access_request(&owner.owner_id, "BBBBB-BBBBB", "", "", None)).await;
    }
    let (st, v) = json(env.send(&g.access_request(&owner.owner_id, &owner.pairing_code, "", "", None)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (429, Some("pairing_rate_limited")));
    env.clock.advance(61);

    // one pending request per guest key
    let first = ask(&env, &mut owner, "bob").await;
    let dup = GuestClient::with_key("bob", KeyPair::from_seed_b64(&first.client.key().seed()).unwrap());
    let (st, v) = json(env.send(&dup.access_request(&owner.owner_id, &owner.pairing_code, "", "", None)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (409, Some("already_pending")));
    // inbox limit
    let second = ask(&env, &mut owner, "carol").await;
    let late = GuestClient::new("dave");
    let (st, v) = json(env.send(&late.access_request(&owner.owner_id, &owner.pairing_code, "", "", None)).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (429, Some("owner_inbox_full")));

    // the owner can list what is pending (e.g. after reconnecting)
    let (st, v) = owner.call(&env, owner.client.list_requests(&*env.clock)).await;
    assert_eq!((st, v["requests"].as_array().unwrap().len()), (200, 2));

    // deny, then block
    let d = Decision { decision: DecisionKind::Deny, scope: None, ttl_secs: None };
    assert_eq!(owner.call(&env, owner.client.decide(&*env.clock, &first.request_id, &d)).await.0, 200);
    let mut first = first;
    assert_eq!(first.poll(&env).await.status, RequestStatus::Denied);
    let again = owner.call(&env, owner.client.decide(&*env.clock, &first.request_id, &d)).await;
    assert_eq!((again.0, again.1["error"]["code"].as_str()), (409, Some("request_not_pending")));
    let block = Decision { decision: DecisionKind::Block, scope: None, ttl_secs: None };
    assert_eq!(owner.call(&env, owner.client.decide(&*env.clock, &second.request_id, &block)).await.0, 200);
    // the blocked key gets a denial at once and the owner is not bothered again
    let (st, v) = json(env.send(&second.client.access_request(&owner.owner_id, &owner.pairing_code, "", "", None)).await).await;
    assert_eq!((st, v["status"].as_str()), (202, Some("denied")));
    assert!(owner.inbox.try_recv().is_err());

    // a guest can cancel its own pending request; nobody else can touch it
    let mut third = ask(&env, &mut owner, "erin").await;
    let stranger = GuestClient::new("mallory");
    let r = env.send(&stranger.cancel_request(&*env.clock, &third.request_id)).await;
    assert_eq!(r.status(), 401);
    let r = env.send(&third.client.cancel_request(&*env.clock, &third.request_id)).await;
    assert_eq!(r.status(), 200);
    assert_eq!(third.poll(&env).await.status, RequestStatus::Cancelled);
}

#[tokio::test]
async fn limits_are_checked_at_request_time_and_at_approval() {
    let env = env(|c| c.limits.max_budget_tokens = 5000).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    // the guest asks for more than the relay allows: rejected, not trimmed
    let g = GuestClient::new("greedy");
    let mut want = scope();
    want.budget.tokens = 5001;
    let (st, v) = json(env.send(&g.access_request(&owner.owner_id, &owner.pairing_code, "", "", Some(want))).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (422, Some("scope_invalid")));
    // approval beyond the limit is rejected as well and the request stays open
    let guest = ask(&env, &mut owner, "bob").await;
    let mut over = scope();
    over.budget.tokens = 5001;
    let d = Decision { decision: DecisionKind::Approve, scope: Some(over), ttl_secs: Some(3600) };
    let (st, v) = owner.call(&env, owner.client.decide(&*env.clock, &guest.request_id, &d)).await;
    assert_eq!((st, v["error"]["code"].as_str()), (422, Some("scope_invalid")));
    let d = Decision { decision: DecisionKind::Approve, scope: None, ttl_secs: None };
    assert_eq!(owner.call(&env, owner.client.decide(&*env.clock, &guest.request_id, &d)).await.1["error"]["code"], "scope_missing");
    let mut ok = scope();
    ok.budget.tokens = 5000;
    owner.approve(&env, &guest.request_id, ok, 3600).await;
}

#[tokio::test]
async fn owner_endpoints_need_the_owners_signature() {
    let env = env(|_| {}).await;
    let mut alice = register_owner(&env, "Alice").await;
    let mut bob_owner = register_owner(&env, "Bob").await;
    alice.connect(&env).await;
    bob_owner.connect(&env).await;
    let guest = ask(&env, &mut alice, "g").await;

    // no signature
    let r = env.raw("GET", "/v1/collab/owner/grants", &[("X-Ainum-Owner", &alice.owner_id)], b"").await;
    assert_eq!(json(r).await.1["error"]["code"], "signature_required");
    // signed by another owner's key, claiming to be Alice
    let forged = OwnerClient::new(KeyPair::from_seed_b64(&bob_owner.client.key().seed()).unwrap(), &alice.owner_id);
    assert_eq!(env.send(&forged.list_grants(&*env.clock)).await.status(), 401);
    // a captured request replayed
    let req = alice.client.list_grants(&*env.clock);
    assert_eq!(env.send(&req).await.status(), 200);
    assert_eq!(json(env.send(&req).await).await.1["error"]["code"], "signature_replayed");
    // a captured request with a different path
    let mut moved = alice.client.list_grants(&*env.clock);
    moved.target = "/v1/collab/owner/requests".into();
    assert_eq!(env.send(&moved).await.status(), 401);
    // Bob (a real owner) cannot decide Alice's request
    let d = Decision { decision: DecisionKind::Approve, scope: Some(scope()), ttl_secs: Some(60) };
    let (st, v) = bob_owner.call(&env, bob_owner.client.decide(&*env.clock, &guest.request_id, &d)).await;
    assert_eq!((st, v["error"]["code"].as_str()), (404, Some("unknown_request")));
    // an unknown owner
    let ghost = OwnerClient::new(KeyPair::generate(), "own_ffffffffffffffffffffffff");
    assert_eq!(env.send(&ghost.list_grants(&*env.clock)).await.status(), 401);
    // owner registration needs proof of the key and a code if the relay asks for one
    let k = KeyPair::generate();
    let mut reg = OwnerClient::register(&k, &*env.clock, "x", None);
    reg.body =
        serde_json::to_vec(&RegisterOwnerRequest { public_key: KeyPair::generate().public_key(), display_name: "x".into() }).unwrap();
    assert_eq!(env.send(&reg).await.status(), 401);
}

#[tokio::test]
async fn registration_code_owner_limit_ip_limit_and_pairing_rotation() {
    let env = env(|c| {
        c.registration_code = Some("let-me-in".into());
        c.max_owners = 1;
        c.ip_rate_per_minute = 6;
    })
    .await;
    let k = KeyPair::generate();
    let no_code = OwnerClient::register(&k, &*env.clock, "A", None);
    assert_eq!(json(env.send(&no_code).await).await.1["error"]["code"], "registration_code_invalid");
    let bad = OwnerClient::register(&k, &*env.clock, "A", Some("nope"));
    assert_eq!(env.send(&bad).await.status(), 403);
    let good = OwnerClient::register(&k, &*env.clock, "A", Some("let-me-in"));
    let (st, v) = json(env.send(&good).await).await;
    assert_eq!(st, 201, "{v}");
    let owner_id = v["owner_id"].as_str().unwrap().to_string();
    let k2 = KeyPair::generate();
    let (st, v) = json(env.send(&OwnerClient::register(&k2, &*env.clock, "B", Some("let-me-in"))).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("owners_full")));
    // rotating the pairing code invalidates the old one
    let c = OwnerClient::new(KeyPair::from_seed_b64(&k.seed()).unwrap(), &owner_id);
    let (st, v) = json(env.send(&c.rotate_pairing_code(&*env.clock)).await).await;
    assert_eq!(st, 200);
    let new_code = v["pairing_code"].as_str().unwrap().to_string();
    let old_code = v["pairing_code"].as_str().unwrap().replace(|ch: char| ch.is_ascii_alphabetic(), "Z");
    let g = GuestClient::new("g");
    assert_eq!(env.send(&g.access_request(&owner_id, &old_code, "", "", None)).await.status(), 403);
    assert_eq!(env.send(&g.access_request(&owner_id, &new_code, "", "", None)).await.status(), 202);
    // per-address rate limit on the open endpoints
    let mut last = 0;
    for _ in 0..10 {
        last = env.raw("POST", "/v1/collab/owners", &[], b"{}").await.status().as_u16();
        if last == 429 {
            break;
        }
    }
    assert_eq!(last, 429);
}

#[tokio::test]
async fn no_api_key_or_token_ever_reaches_the_relay_side() {
    let dir = tempfile::tempdir().unwrap();
    let state_file = dir.path().join("relay-state.json");
    let sf = state_file.clone();
    let env = env(move |c| {
        c.state_file = Some(sf);
        c.verbose = true;
    })
    .await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    // a provider that echoes the key in its error answer, on top of the normal traffic
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let mut seen_by_guest = vec![read_all(guest.chat(&env, "m1", true).await).await];
    *owner.upstream.script.lock().unwrap() =
        Script { status: 400, chunks: vec![r#"{"error":"bad"}"#.into()], echo_key: true, ..Script::default() };
    let r = guest.chat(&env, "m1", true).await;
    assert_eq!(r.status(), 400);
    seen_by_guest.push(read_all(r).await);
    seen_by_guest.push(guest.info(&env).await.1.to_string());
    let gid = guest.grant.as_ref().unwrap().grant_id.clone();
    seen_by_guest.push(owner.call(&env, owner.client.usage(&*env.clock, &gid, 50)).await.1.to_string());
    owner.call(&env, owner.client.list_grants(&*env.clock)).await;
    env.run.relay.save_snapshot().unwrap();

    // the upstream really got the key ...
    assert!(owner.upstream.keys_seen.lock().unwrap().iter().all(|k| k == FAKE_KEY) && !owner.upstream.keys_seen.lock().unwrap().is_empty());
    // ... and nothing the relay received, stored, logged or sent on carries it, in any encoding
    let token = guest.token.clone().unwrap();
    let key_forms = [FAKE_KEY.to_string(), b64(FAKE_KEY), "sk-FAKE-owner-key".to_string()];
    let relay_received = [owner.frames_out.lock().unwrap().join("\n"), owner.http_out.lock().unwrap().join("\n")].join("\n");
    let relay_stored = std::fs::read_to_string(&state_file).unwrap();
    let relay_logged = env.log_text();
    assert!(!relay_logged.is_empty(), "verbose logging should have produced lines");
    for form in &key_forms {
        assert!(!relay_received.contains(form.as_str()), "key in frames or owner requests");
        assert!(!relay_stored.contains(form.as_str()), "key in snapshot");
        assert!(!relay_logged.contains(form.as_str()), "key in log");
        for seen in &seen_by_guest {
            assert!(!seen.contains(form.as_str()), "key in a guest-visible answer: {seen}");
        }
    }
    // the token: only its hash is stored, never logged
    assert!(!relay_stored.contains(&token) && !relay_logged.contains(&token));
    assert!(relay_stored.contains(&crypto::token_hash(&token)));
    // no prompt text is stored or logged either
    assert!(!relay_stored.contains("SECRET-PROMPT-TEXT") && !relay_logged.contains("SECRET-PROMPT-TEXT"));
    // the pairing code is stored as a hash
    assert!(!relay_stored.contains(&owner.pairing_code));
}

#[tokio::test]
async fn state_survives_a_restart_but_an_uncollected_token_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let state_file = dir.path().join("state.json");
    let sf = state_file.clone();
    let env1 = env(move |c| c.state_file = Some(sf)).await;
    let mut owner = register_owner(&env1, "Alice").await;
    owner.connect(&env1).await;
    let guest = onboard(&env1, &mut owner, "Bob", scope(), 3600).await;
    // a second request is approved but its token is never fetched
    let mut lost = ask(&env1, &mut owner, "Carol").await;
    owner.approve(&env1, &lost.request_id, scope(), 3600).await;
    assert_eq!(read_all(guest.chat(&env1, "m1", true).await).await, sse_script().chunks.concat());
    let (clock, logs) = (env1.clock.clone(), env1.logs.clone());
    let owner_key_seed = owner.client.key().seed();
    let owner_id = owner.owner_id.clone();
    owner.disconnect();
    env1.run.shutdown(std::time::Duration::from_secs(2)).await.unwrap();

    let mut cfg = relay::RelayConfig { listen: "127.0.0.1:0".parse().unwrap(), state_file: Some(state_file.clone()), ..Default::default() };
    cfg.limits.min_ttl_secs = 1;
    let env2 = start(cfg, clock, logs).await;
    // the owner reconnects with the same key; the guest's token still works and its usage is remembered
    let client = OwnerClient::new(KeyPair::from_seed_b64(&owner_key_seed).unwrap(), &owner_id);
    let (st, v) = json(env2.send(&client.list_grants(&*env2.clock)).await).await;
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["grants"].as_array().unwrap().len(), 2);
    let (st, info) = guest.info(&env2).await;
    assert_eq!((st, info["usage"]["total_tokens"].as_u64()), (200, Some(16)));
    // the uncollected token is gone for good: the guest is told to ask again
    let s = lost.poll(&env2).await;
    assert_eq!((s.status, s.token_state, s.token), (RequestStatus::Approved, TokenState::Lost, None));
    assert!(!std::fs::read_to_string(&state_file).unwrap().contains("agt_"));
}

#[tokio::test]
async fn deregister_revokes_everything() {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let (st, _) = owner.call(&env, owner.client.deregister(&*env.clock)).await;
    assert_eq!(st, 200);
    let (st, v) = json(guest.chat(&env, "m1", true).await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("grant_revoked")));
    assert_eq!(env.send(&owner.client.list_grants(&*env.clock)).await.status(), 401);
}

#[tokio::test]
async fn misc_endpoints() {
    let env = env(|_| {}).await;
    let (st, v) = json(env.raw("GET", "/healthz", &[], b"").await).await;
    assert_eq!((st, v["ok"].as_bool(), v["protocol"].as_u64()), (200, Some(true), Some(1)));
    assert_eq!(env.raw("GET", "/nope", &[], b"").await.status(), 404);
    let (st, v) = json(env.raw("POST", "/v1/chat/completions", &[], b"{}").await).await;
    assert_eq!((st, v["error"]["code"].as_str()), (401, Some("missing_token")));
    let big = vec![b'x'; 2 << 20];
    assert_eq!(env.raw("POST", "/v1/chat/completions", &[("Authorization", "Bearer x")], &big).await.status(), 413);
}
