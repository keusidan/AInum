//! The owner's side of the provider call: which models are enabled, the key lookup and the HTTP call.
//!
//! The API key is read from the secret store (or the provider's environment variable) at the moment of
//! one call and handed to the HTTP client only. It is never kept in a field, logged, put into an error
//! text or sent to the relay.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use arce_base::collab::owner_agent::{ByteStream, KeyLookup, SecretString, Upstream, UpstreamError, UpstreamRequest, UpstreamResponse};
use futures_util::future::BoxFuture;
use futures_util::{StreamExt, stream};

use super::is_shared_provider;
use crate::provider::{self, ProviderConfig};
use crate::secrets::SecretStore;
use crate::settings::{Paths, ShareSettings};

/// The providers the owner has configured in the user's own settings file (a project's file is not a
/// source of keys to share), without the ones that are themselves somebody else's shared access.
pub fn owner_providers(paths: &Paths) -> Vec<ProviderConfig> {
    crate::cli::user_providers(paths).unwrap_or_default().into_iter().filter(|p| !is_shared_provider(&p.id)).collect()
}

/// What `share.models` resolves to.
#[derive(Clone, Debug, Default)]
pub struct EnabledModels {
    /// model id -> provider id
    pub models: BTreeMap<String, String>,
    pub problems: Vec<String>,
}

/// Resolves the `provider|model` entries of `share.models`. A model offered to guests is named by its
/// id alone, so two providers cannot enable the same id.
pub fn enabled_models(settings: &ShareSettings, providers: &[ProviderConfig]) -> EnabledModels {
    let mut out = EnabledModels::default();
    for entry in &settings.models {
        let Some((pid, model)) = entry.split_once('|').map(|(p, m)| (p.trim(), m.trim())).filter(|(p, m)| !p.is_empty() && !m.is_empty())
        else {
            out.problems.push(format!("{entry}: use the form provider|model"));
            continue;
        };
        if is_shared_provider(pid) {
            out.problems.push(format!("{entry}: a model shared with you can't be shared again"));
            continue;
        }
        let Some(p) = providers.iter().find(|p| p.id == pid) else {
            out.problems.push(format!("{entry}: no provider {pid} (ainum providers list)"));
            continue;
        };
        if p.model(model).is_none() && !p.models.is_empty() {
            out.problems.push(format!("{entry}: {pid} has no such model (ainum providers add-model {pid} {model})"));
            continue;
        }
        if provider::sends_secrets_in_the_clear(&p.base_url) {
            out.problems.push(format!("{entry}: the endpoint of {pid} is not encrypted (use https)"));
            continue;
        }
        match out.models.get(model) {
            Some(prev) if prev != pid => {
                out.problems.push(format!("{entry}: model name {model} is also shared from {prev} (only one model per name)"))
            }
            _ => {
                out.models.insert(model.to_string(), pid.to_string());
            }
        }
    }
    out
}

/// Keys from the owner's secret store, read at call time (the file is read again for every lookup, so
/// a key that is replaced or removed takes effect at once, and none is held in memory between calls).
pub struct StoreKeys {
    paths: Paths,
    /// provider id -> the environment variable the provider names for its key (may be empty)
    env_names: BTreeMap<String, String>,
}

impl StoreKeys {
    pub fn new(paths: &Paths, providers: &[ProviderConfig]) -> StoreKeys {
        StoreKeys { paths: paths.clone(), env_names: providers.iter().map(|p| (p.id.clone(), p.api_key_env.clone())).collect() }
    }
}

impl KeyLookup for StoreKeys {
    fn lookup(&self, upstream_id: &str) -> Option<SecretString> {
        let env = self.env_names.get(upstream_id).filter(|n| !n.is_empty());
        let from_env = env.and_then(|n| std::env::var(n).ok()).filter(|v| !v.is_empty());
        let value = from_env.or_else(|| SecretStore::load(self.paths.secrets_file()).value(upstream_id))?;
        Some(SecretString::new(value))
    }
}

/// `POST <provider base>/chat/completions` with the owner's key.
pub struct ProviderUpstream {
    client: reqwest::Client,
    providers: BTreeMap<String, ProviderConfig>,
    idle: Duration,
}

impl ProviderUpstream {
    pub fn new(providers: &[ProviderConfig], settings: &ShareSettings) -> ProviderUpstream {
        // No redirects: a redirect must not carry the key to another place.
        let client = arce_base::http::client_builder()
            .connect_timeout(Duration::from_secs(settings.upstream_connect_timeout_secs))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("arce-ai-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("http client");
        ProviderUpstream {
            client,
            providers: providers.iter().map(|p| (p.id.clone(), p.clone())).collect(),
            idle: Duration::from_secs(settings.upstream_idle_timeout_secs),
        }
    }
}

impl Upstream for ProviderUpstream {
    fn chat(&self, req: UpstreamRequest) -> BoxFuture<'_, Result<UpstreamResponse, UpstreamError>> {
        Box::pin(async move {
            let provider = self.providers.get(&req.upstream_id).ok_or_else(|| UpstreamError("unknown provider".into()))?;
            if provider::sends_secrets_in_the_clear(&provider.base_url) {
                return Err(UpstreamError("the provider address is not encrypted".into()));
            }
            let mut b = self
                .client
                .post(crate::llm::chat_url(&provider.base_url))
                .header("Content-Type", "application/json")
                .bearer_auth(req.api_key.expose())
                .body(req.body);
            for (k, v) in &provider.headers {
                b = b.header(k, v);
            }
            let resp = match tokio::time::timeout(self.idle, b.send()).await {
                Ok(Ok(r)) => r,
                // reqwest errors carry the URL, never the key; still, only a fixed text goes on
                Ok(Err(_)) | Err(_) => return Err(UpstreamError("the provider did not answer".into())),
            };
            let status = resp.status().as_u16();
            let content_type = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(String::from);
            Ok(UpstreamResponse { status, content_type, body: idle_limited(resp.bytes_stream(), self.idle) })
        })
    }
}

/// The body as a stream of byte vectors that fails when nothing arrives for [idle].
fn idle_limited<S, B>(body: S, idle: Duration) -> ByteStream
where
    S: futures_util::Stream<Item = Result<B, reqwest::Error>> + Send + Unpin + 'static,
    B: AsRef<[u8]>,
{
    stream::unfold((body, false), move |(mut s, done)| async move {
        if done {
            return None;
        }
        match tokio::time::timeout(idle, s.next()).await {
            Ok(Some(Ok(b))) => Some((Ok(b.as_ref().to_vec()), (s, false))),
            Ok(Some(Err(_))) => Some((Err(UpstreamError("the provider's answer broke off".into())), (s, true))),
            Ok(None) => None,
            Err(_) => Some((Err(UpstreamError("the provider stopped answering".into())), (s, true))),
        }
    })
    .boxed()
}

/// Both halves for an agent.
pub fn agent_io(paths: &Paths, providers: &[ProviderConfig], settings: &ShareSettings) -> (Arc<dyn KeyLookup>, Arc<dyn Upstream>) {
    (Arc::new(StoreKeys::new(paths, providers)), Arc::new(ProviderUpstream::new(providers, settings)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::ModelConfig;

    fn provider(id: &str, url: &str, models: &[&str]) -> ProviderConfig {
        ProviderConfig {
            id: id.into(),
            base_url: url.into(),
            models: models.iter().map(|m| ModelConfig { id: (*m).into(), ..Default::default() }).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn only_listed_models_of_known_providers_are_enabled() {
        let providers = vec![provider("a", "https://a.test/v1", &["m1", "m2"]), provider("b", "https://b.test/v1", &["m2"])];
        let s = ShareSettings {
            models: vec![
                "a|m1".into(),
                "b|m2".into(),
                "a|m2".into(),  // same id as b|m2
                "a|zzz".into(), // not configured
                "c|m1".into(),  // no such provider
                "m1".into(),    // bad form
                "shared-x|m1".into(),
            ],
            ..Default::default()
        };
        let e = enabled_models(&s, &providers);
        assert_eq!(e.models.get("m1").map(String::as_str), Some("a"));
        assert_eq!(e.models.get("m2").map(String::as_str), Some("b"));
        assert_eq!(e.models.len(), 2);
        assert_eq!(e.problems.len(), 5, "{:?}", e.problems);
    }

    #[test]
    fn a_provider_in_the_clear_is_not_offered() {
        let providers = vec![provider("a", "http://api.example.com/v1", &["m1"]), provider("l", "http://127.0.0.1:1/v1", &["m1"])];
        let s = ShareSettings { models: vec!["a|m1".into()], ..Default::default() };
        let e = enabled_models(&s, &providers);
        assert!(e.models.is_empty() && e.problems.len() == 1);
        let s = ShareSettings { models: vec!["l|m1".into()], ..Default::default() };
        assert_eq!(enabled_models(&s, &providers).models.len(), 1, "the house is fine");
    }

    #[test]
    fn keys_are_read_at_call_time_and_print_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths { config_dir: dir.path().join("c"), data_dir: dir.path().join("d") };
        let keys = StoreKeys::new(&paths, &[provider("p", "https://p.test/v1", &[])]);
        assert!(keys.lookup("p").is_none());
        let mut store = SecretStore::load(paths.secrets_file());
        store.items.insert("p".into(), crate::secrets::StoredSecret { value: "sk-FAKE-1".into(), hosts: vec![] });
        store.save().unwrap();
        let k = keys.lookup("p").unwrap();
        assert_eq!(k.expose(), "sk-FAKE-1");
        assert!(!format!("{k:?}").contains("sk-FAKE-1"));
        store.items.get_mut("p").unwrap().value = "sk-FAKE-2".into();
        store.save().unwrap();
        assert_eq!(keys.lookup("p").unwrap().expose(), "sk-FAKE-2", "a replaced key is used at once");
    }
}
