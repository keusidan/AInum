//! The golden vectors of `spec/collab/vectors/*.json` against the Rust implementation.

use std::collections::HashMap;
use std::path::PathBuf;

use arce_base::collab::chat::{UsageTracker, estimated_cost, parse_chat_request};
use arce_base::collab::crypto::{self, KeyPair, ReplayGuard, RequestRef, SigParts};
use arce_base::collab::meter::{Meter, Ticket, UseError, estimate_tokens};
use arce_base::collab::scope::{self, Scope, ScopeLimits};
use serde_json::Value;

fn load(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../spec/collab/vectors").join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))).unwrap()
}

fn hex_to_32(hex: &str) -> [u8; 32] {
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
    }
    out
}

#[test]
fn token_vectors() {
    let v = load("tokens.json");
    for t in v["tokens"].as_array().unwrap() {
        let token = crypto::token_from_bytes(&hex_to_32(t["bytes_hex"].as_str().unwrap()));
        assert_eq!(token, t["token"].as_str().unwrap(), "{}", t["name"]);
        assert_eq!(crypto::token_hash(&token), t["hash"].as_str().unwrap(), "{}", t["name"]);
    }
    for c in v["looks_like_token"].as_array().unwrap() {
        assert_eq!(crypto::looks_like_token(c["text"].as_str().unwrap()), c["expect"].as_bool().unwrap(), "{}", c["text"]);
    }
    for c in v["pairing_codes"].as_array().unwrap() {
        let (owner, code) = (c["owner_id"].as_str().unwrap(), c["code"].as_str().unwrap());
        assert_eq!(crypto::normalize_pairing_code(code), c["normalized"].as_str().unwrap());
        assert_eq!(crypto::pairing_code_hash(owner, code), c["hash"].as_str().unwrap());
    }
    for f in v["fingerprints"].as_array().unwrap() {
        let kp = KeyPair::from_seed(&hex_to_32(f["seed_hex"].as_str().unwrap()));
        assert_eq!(kp.public_key(), f["public_key"].as_str().unwrap());
        assert_eq!(crypto::fingerprint(&kp.public_key()).unwrap(), f["fingerprint"].as_str().unwrap());
    }
    for r in v["redaction"].as_array().unwrap() {
        assert_eq!(crypto::redact_tokens(r["input"].as_str().unwrap()), r["output"].as_str().unwrap());
    }
}

#[test]
fn signature_vectors() {
    let v = load("signature.json");
    let kp = KeyPair::from_seed(&hex_to_32(v["seed_hex"].as_str().unwrap()));
    let pk = v["public_key"].as_str().unwrap();
    assert_eq!(kp.public_key(), pk);
    let cases = v["cases"].as_array().unwrap();
    for c in cases {
        let body = c["body_utf8"].as_str().unwrap().as_bytes();
        assert_eq!(crypto::sha256_hex(body), c["body_sha256"].as_str().unwrap());
        let base = crypto::signature_base(
            c["subject"].as_str().unwrap(),
            c["method"].as_str().unwrap(),
            c["target"].as_str().unwrap(),
            c["timestamp"].as_u64().unwrap(),
            c["nonce"].as_str().unwrap(),
            body,
        )
        .unwrap();
        assert_eq!(base, c["base_string"].as_str().unwrap(), "{}", c["name"]);
        let sig = kp.sign(base.as_bytes());
        assert_eq!(sig, c["signature"].as_str().unwrap(), "{}", c["name"]);
    }
    let by_name: HashMap<&str, &Value> = cases.iter().map(|c| (c["name"].as_str().unwrap(), c)).collect();
    let run = |base_case: &Value, over: &Value, now: u64, skew: u64, guard: &mut ReplayGuard| -> String {
        let pick = |k: &str| over.get(k).unwrap_or(&base_case[k]).clone();
        let parts = SigParts {
            timestamp: base_case["timestamp"].as_u64().unwrap(),
            nonce: pick("nonce").as_str().unwrap().to_string(),
            signature: pick("signature").as_str().unwrap().to_string(),
        };
        let _ = skew;
        let (subject, method, target, body) = (pick("subject"), pick("method"), pick("target"), pick("body_utf8"));
        let req = RequestRef {
            subject: subject.as_str().unwrap(),
            method: method.as_str().unwrap(),
            target: target.as_str().unwrap(),
            body: body.as_str().unwrap().as_bytes(),
        };
        match guard.verify(now, pk, &req, &parts) {
            Ok(()) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        }
    };
    for n in v["negative"].as_array().unwrap() {
        let base_case = by_name[n["use"].as_str().unwrap()];
        let mut guard = ReplayGuard::new(n["skew_secs"].as_u64().unwrap());
        let got = run(base_case, &n["override"], n["now"].as_u64().unwrap(), n["skew_secs"].as_u64().unwrap(), &mut guard);
        assert_eq!(got, n["expect"].as_str().unwrap(), "{}", n["name"]);
    }
    let r = &v["replay"];
    let base_case = by_name[r["use"].as_str().unwrap()];
    let mut guard = ReplayGuard::new(r["skew_secs"].as_u64().unwrap());
    for expect in r["expect"].as_array().unwrap() {
        let got = run(base_case, &Value::Null, r["now"].as_u64().unwrap(), 0, &mut guard);
        assert_eq!(got, expect.as_str().unwrap());
    }
}

#[test]
fn scope_validation_vectors() {
    let v = load("scope_validation.json");
    let limits: ScopeLimits = serde_json::from_value(v["limits"].clone()).unwrap();
    for c in v["cases"].as_array().unwrap() {
        let s: Scope = serde_json::from_value(c["scope"].clone()).unwrap();
        let got = match scope::validate(&s, c["ttl_secs"].as_u64().unwrap(), &limits) {
            Ok(()) => "ok".to_string(),
            Err(e) => e.code().to_string(),
        };
        assert_eq!(got, c["expect"].as_str().unwrap(), "{}", c["name"]);
    }
}

fn use_code(r: &Result<Ticket, UseError>) -> (String, Option<u64>) {
    match r {
        Ok(_) => ("ok".into(), None),
        Err(e) => (e.code().into(), e.retry_after_secs()),
    }
}

#[test]
fn metering_vectors() {
    let v = load("metering.json");
    for e in v["estimate_tokens"].as_array().unwrap() {
        assert_eq!(estimate_tokens(e["bytes"].as_u64().unwrap() as usize), e["tokens"].as_u64().unwrap());
    }
    for c in v["request_cost"].as_array().unwrap() {
        let body = serde_json::to_vec(&c["request"]).unwrap();
        let info = parse_chat_request(&body).unwrap();
        assert_eq!(
            estimated_cost(c["body_len"].as_u64().unwrap() as usize, &info, c["assumed_max_tokens"].as_u64().unwrap()),
            c["cost"].as_u64().unwrap()
        );
    }
    for s in v["scenarios"].as_array().unwrap() {
        let name = s["name"].as_str().unwrap();
        let scope: Scope = serde_json::from_value(s["scope"].clone()).unwrap();
        let created = s["created_at"].as_u64().unwrap();
        let mut meter = Meter::new();
        let mut tickets: HashMap<String, Ticket> = HashMap::new();
        for st in s["steps"].as_array().unwrap() {
            match st["op"].as_str().unwrap() {
                "admit" => {
                    let r = meter.admit(st["now"].as_u64().unwrap(), &scope, created, st["estimate"].as_u64().unwrap());
                    let (code, retry) = use_code(&r);
                    assert_eq!(code, st["expect"].as_str().unwrap(), "{name}: {st}");
                    if code != "ok" {
                        assert_eq!(retry, st["retry_after_secs"].as_u64(), "{name}: {st}");
                    }
                    if let (Ok(t), Some(id)) = (r, st["ticket"].as_str()) {
                        tickets.insert(id.to_string(), t);
                    }
                }
                "finish" => meter.finish(
                    st["now"].as_u64().unwrap(),
                    &scope,
                    created,
                    tickets[st["ticket"].as_str().unwrap()],
                    st["actual"].as_u64().unwrap(),
                ),
                "abort" => meter.abort(tickets[st["ticket"].as_str().unwrap()]),
                "view" => {
                    let got = serde_json::to_value(meter.view(st["now"].as_u64().unwrap(), &scope, created)).unwrap();
                    assert_eq!(got, st["expect"], "{name}: {st}");
                }
                other => panic!("unknown op {other}"),
            }
        }
    }
}

#[test]
fn chat_vectors() {
    let v = load("chat.json");
    for r in v["requests"].as_array().unwrap() {
        let got = parse_chat_request(r["body"].as_str().unwrap().as_bytes());
        match (got, r.get("error")) {
            (Ok(info), None) => {
                let e = &r["expect"];
                assert_eq!(info.model, e["model"].as_str().unwrap());
                assert_eq!(info.stream, e["stream"].as_bool().unwrap());
                assert_eq!(info.uses_tools, e["uses_tools"].as_bool().unwrap());
                assert_eq!(info.max_tokens, e["max_tokens"].as_u64());
                assert_eq!(info.choices, e["choices"].as_u64().unwrap());
            }
            (Err(err), Some(code)) => assert_eq!(err.code(), code.as_str().unwrap(), "{}", r["name"]),
            (got, _) => panic!("{}: {got:?}", r["name"]),
        }
    }
    for r in v["responses"].as_array().unwrap() {
        let mut t = UsageTracker::new(r["stream"].as_bool().unwrap());
        t.feed(r["response"].as_str().unwrap().as_bytes());
        let u = t.finish(r["prompt_bytes"].as_u64().unwrap() as usize);
        assert_eq!(
            (u.prompt_tokens, u.completion_tokens),
            (r["usage"]["prompt_tokens"].as_u64().unwrap(), r["usage"]["completion_tokens"].as_u64().unwrap()),
            "{}",
            r["name"]
        );
    }
}
