//! D21: revoking or pausing a grant (or its expiry) stops an answer that is already streaming.
//! The upstream is a slow fake: it sends one chunk and then waits, so the stream is "in the middle" when the
//! owner acts.

mod common;

use std::sync::Arc;
use std::time::Duration;

use arce_base::collab::meter::estimate_tokens;
use arce_base::collab::protocol::GrantUpdate;
use common::*;
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::Notify;

/// What a stopped stream must look like to the guest: the first chunk that was already sent, then an
/// OpenAI-style error event and `[DONE]`, and an orderly end of the body (no transport error).
async fn read_to_orderly_end(resp: reqwest::Response) -> (String, Value) {
    let mut s = resp.bytes_stream();
    let mut out = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(5), s.next()).await.expect("the stream hangs") {
            Some(Ok(b)) => out.extend_from_slice(&b),
            Some(Err(e)) => panic!("the stream was aborted instead of ended: {e}"),
            None => break,
        }
    }
    let text = String::from_utf8(out).unwrap();
    let events: Vec<&str> = text.split("\n\n").filter(|e| !e.is_empty()).collect();
    assert_eq!(events.last().copied(), Some("data: [DONE]"), "{text}");
    let err = events[events.len() - 2].strip_prefix("data: ").expect("an error event before [DONE]");
    (text.clone(), serde_json::from_str(err).unwrap_or_else(|_| panic!("not json: {err}")))
}

fn first_chunk() -> String {
    sse_script().chunks[0].clone()
}

/// Tokens the first chunk costs: the prompt estimate plus the estimate for the text seen ("hel" = 3 bytes).
fn first_chunk_cost() -> u64 {
    estimate_tokens(GuestRig::chat_body("m1", true).len()) + estimate_tokens(3)
}

async fn slow_setup() -> (Env, OwnerRig, GuestRig, String, Arc<Notify>) {
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let gid = guest.grant.as_ref().unwrap().grant_id.clone();
    let gate = Arc::new(Notify::new());
    owner.upstream.script.lock().unwrap().gate = Some(gate.clone());
    (env, owner, guest, gid, gate)
}

async fn wait_idle(owner: &OwnerRig) {
    wait_until("the owner agent to drop the job", || owner.agent.running_jobs() == 0).await;
}

#[tokio::test]
async fn revoke_cuts_a_running_stream_and_charges_what_was_used() {
    let (env, owner, guest, gid, _gate) = slow_setup().await;
    let resp = guest.chat(&env, "m1", true).await;
    assert_eq!(resp.status(), 200);
    // the first chunk is on its way; the rest of the upstream answer never comes
    let started = std::time::Instant::now();
    let reading = tokio::spawn(read_to_orderly_end(resp));
    wait_until("the first chunk to reach the owner agent", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let (st, _) = owner.call(&env, owner.client.revoke_grant(&*env.clock, &gid)).await;
    assert_eq!(st, 200);
    let (text, err) = reading.await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(3), "the cut must be immediate, not at an idle timeout");
    assert!(text.starts_with(&first_chunk()), "what was already delivered stays: {text}");
    assert_eq!((err["error"]["code"].as_str(), err["error"]["type"].as_str()), (Some("grant_revoked"), Some("ainum_error")));

    // the relay told the owner agent: the provider call is gone and the usage so far is booked on both sides
    wait_idle(&owner).await;
    assert_eq!(owner.agent.grants()[0].usage.inflight, 0);
    assert_eq!(owner.agent.grants()[0].usage.used_tokens, first_chunk_cost(), "agent ledger");
    let (_, info) = guest.info(&env).await;
    assert_eq!((info["state"].as_str(), info["usage"]["inflight"].as_u64()), (Some("revoked"), Some(0)));
    assert_eq!(info["usage"]["used_tokens"].as_u64(), Some(first_chunk_cost()), "relay meter");
    let (_, usage) = owner.call(&env, owner.client.usage(&*env.clock, &gid, 10)).await;
    assert_eq!(usage["entries"].as_array().unwrap().len(), 1, "{usage}");
    assert_eq!(usage["entries"][0]["status"], 401);
    assert_eq!(usage["entries"][0]["completion_tokens"], 1);
}

#[tokio::test]
async fn pause_cuts_a_running_stream_and_resume_does_not_bring_it_back() {
    let (env, owner, guest, gid, gate) = slow_setup().await;
    let resp = guest.chat(&env, "m1", true).await;
    assert_eq!(resp.status(), 200);
    let reading = tokio::spawn(read_to_orderly_end(resp));
    wait_until("the upstream call", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let pause = GrantUpdate { paused: Some(true), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &pause)).await.0, 200);
    let (text, err) = reading.await.unwrap();
    assert!(text.starts_with(&first_chunk()));
    assert_eq!(err["error"]["code"], "grant_paused");

    // resume at once and let the (dead) upstream answer finish: nothing of the old request comes back
    let resume = GrantUpdate { paused: Some(false), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &resume)).await.0, 200);
    gate.notify_waiters();
    gate.notify_one();
    wait_idle(&owner).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (_, info) = guest.info(&env).await;
    assert_eq!((info["state"].as_str(), info["usage"]["inflight"].as_u64()), (Some("active"), Some(0)));
    assert_eq!(info["usage"]["used_tokens"].as_u64(), Some(first_chunk_cost()), "the cut request is charged once, as far as it got");
    assert_eq!(info["usage"]["total_requests"].as_u64(), Some(1));
    assert_eq!(owner.agent.grants()[0].usage.used_tokens, first_chunk_cost());

    // a new request after the resume is a new job and works
    owner.upstream.script.lock().unwrap().gate = None;
    let again = guest.chat(&env, "m1", true).await;
    assert_eq!(again.status(), 200);
    assert_eq!(read_all(again).await, sse_script().chunks.concat());
}

#[tokio::test]
async fn pause_while_the_provider_has_not_answered_gives_a_plain_error() {
    // the normal situation of an answer that is not streamed: a long wait before the first byte
    let env = env(|_| {}).await;
    let mut owner = register_owner(&env, "Alice").await;
    owner.connect(&env).await;
    let guest = onboard(&env, &mut owner, "Bob", scope(), 3600).await;
    let gid = guest.grant.as_ref().unwrap().grant_id.clone();
    let head_gate = Arc::new(Notify::new());
    owner.upstream.script.lock().unwrap().head_gate = Some(head_gate);
    let pending = {
        let (e, g) = (env.http.clone(), guest.token.clone().unwrap());
        let url = format!("{}/v1/chat/completions", env.base);
        tokio::spawn(async move { e.post(url).bearer_auth(g).body(GuestRig::chat_body("m1", false)).send().await.unwrap() })
    };
    wait_until("the owner agent to be waiting for the provider", || owner.agent.running_jobs() == 1).await;
    let upd = GrantUpdate { paused: Some(true), ..Default::default() };
    assert_eq!(owner.call(&env, owner.client.update_grant(&*env.clock, &gid, &upd)).await.0, 200);
    let (st, v) = json(tokio::time::timeout(Duration::from_secs(5), pending).await.expect("hangs").unwrap()).await;
    assert_eq!((st, v["error"]["code"].as_str()), (403, Some("grant_paused")));
    wait_idle(&owner).await;
    let (_, info) = guest.info(&env).await;
    assert_eq!(
        (info["usage"]["inflight"].as_u64(), info["usage"]["used_tokens"].as_u64()),
        (Some(0), Some(0)),
        "nothing was delivered, nothing is charged"
    );
}

#[tokio::test]
async fn the_owner_agent_alone_can_cut_a_stream_with_a_clear_end() {
    // the relay does not know (a local revoke at the owner, or an expiry the relay has not noticed yet)
    let (env, owner, guest, gid, _gate) = slow_setup().await;
    let resp = guest.chat(&env, "m1", true).await;
    let reading = tokio::spawn(read_to_orderly_end(resp));
    wait_until("the upstream call", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    owner.agent.revoke(&gid).unwrap();
    let (text, err) = reading.await.unwrap();
    assert!(text.starts_with(&first_chunk()));
    assert_eq!(err["error"]["code"], "grant_revoked");
    wait_idle(&owner).await;
    assert_eq!(owner.agent.grants()[0].usage.used_tokens, first_chunk_cost());
    let (_, info) = guest.info(&env).await;
    assert_eq!(info["usage"]["inflight"].as_u64(), Some(0), "the relay released the slot too");
    assert_eq!(info["usage"]["used_tokens"].as_u64(), Some(first_chunk_cost()));
}

#[tokio::test]
async fn expiry_cuts_a_running_stream() {
    let (env, owner, guest, _gid, _gate) = slow_setup().await;
    let resp = guest.chat(&env, "m1", true).await;
    let reading = tokio::spawn(read_to_orderly_end(resp));
    wait_until("the upstream call", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    env.clock.advance(3601);
    let (text, err) = reading.await.unwrap();
    assert!(text.starts_with(&first_chunk()));
    assert_eq!(err["error"]["code"], "grant_expired");
    wait_idle(&owner).await;
    assert_eq!(owner.agent.grants()[0].usage.inflight, 0);
}

#[tokio::test]
async fn a_cut_in_the_middle_of_an_event_never_leaves_half_an_event() {
    let (env, owner, guest, gid, _gate) = slow_setup().await;
    // the first chunk ends inside an event
    {
        let mut s = owner.upstream.script.lock().unwrap();
        s.chunks = vec!["data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"del".into(), "ta\"}]}\n\n".into()];
    }
    let resp = guest.chat(&env, "m1", true).await;
    let reading = tokio::spawn(read_to_orderly_end(resp));
    wait_until("the upstream call", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    owner.call(&env, owner.client.revoke_grant(&*env.clock, &gid)).await;
    let (text, _) = reading.await.unwrap();
    for event in text.split("\n\n").filter(|e| !e.is_empty() && *e != "data: [DONE]") {
        let json = event.strip_prefix("data: ").unwrap();
        serde_json::from_str::<Value>(json).unwrap_or_else(|_| panic!("a broken event reached the guest: {json}"));
    }
}

#[tokio::test]
async fn a_plain_json_answer_that_is_cut_is_aborted_not_completed() {
    let (env, owner, guest, gid, _gate) = slow_setup().await;
    {
        let mut s = owner.upstream.script.lock().unwrap();
        s.chunks = vec![r#"{"choices":[{"message":{"content":"x"}}"#.into(), "]}".into()];
        s.content_type = Some("application/json".into());
    }
    let resp = guest.chat(&env, "m1", false).await;
    assert_eq!(resp.status(), 200);
    wait_until("the upstream call", || owner.upstream.calls.lock().unwrap().len() == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    owner.call(&env, owner.client.revoke_grant(&*env.clock, &gid)).await;
    let mut s = resp.bytes_stream();
    let mut aborted = false;
    while let Some(c) = tokio::time::timeout(Duration::from_secs(5), s.next()).await.expect("hang") {
        if c.is_err() {
            aborted = true;
            break;
        }
    }
    assert!(aborted, "a cut JSON body must not look complete");
    wait_idle(&owner).await;
}
