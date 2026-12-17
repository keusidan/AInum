//! Models treated specially, from what their makers publish (the model cards), used only where the user set
//! nothing: DeepSeek V4 (`temperature` 1.0, `top_p` 1.0, replies up to 256K in a 1M context) and GLM-5
//! (`temperature` 1.0, `top_p` 0.95, replies up to 128K in a 1M context). A model without a hint is left to
//! the app's own values.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFamily {
    Deepseek,
    Glm,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ModelHint {
    pub family: ModelFamily,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    /// the reply length the maker recommends (a reasoning model spends part of it on thinking)
    pub max_tokens: Option<u32>,
    pub context_tokens: Option<u32>,
}

static RE_GLM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|[^a-z])glm[-_ ]?\d").unwrap());
static RE_GLM_MAJOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"glm[-_ ]?(\d+)").unwrap());

pub fn family_of(model_id: &str) -> ModelFamily {
    let id = model_id.to_lowercase();
    if id.contains("deepseek") {
        ModelFamily::Deepseek
    } else if RE_GLM.is_match(&id) {
        ModelFamily::Glm
    } else {
        ModelFamily::Other
    }
}

/// The maker's recommendation for `[model_id]`, for the versions the cards describe.
pub fn hint_of(model_id: &str) -> Option<ModelHint> {
    let id = model_id.to_lowercase();
    match family_of(&id) {
        ModelFamily::Deepseek => id.contains("v4").then_some(ModelHint {
            family: ModelFamily::Deepseek,
            temperature: Some(1.0),
            top_p: Some(1.0),
            max_tokens: Some(262_144),
            context_tokens: Some(1_048_576),
        }),
        ModelFamily::Glm => {
            let major: u32 = RE_GLM_MAJOR.captures(&id).and_then(|c| c[1].parse().ok())?;
            (major >= 5).then_some(ModelHint {
                family: ModelFamily::Glm,
                temperature: Some(1.0),
                top_p: Some(0.95),
                max_tokens: Some(128_000),
                context_tokens: Some(1_048_576),
            })
        }
        ModelFamily::Other => None,
    }
}

/// Left for the provider's own overhead, and the shortest reply that is always allowed.
const MARGIN: u64 = 512;
const FLOOR: u64 = 256;

/// The `max_tokens` to send, as the app decides it: the model's own setting wins; next a length the user
/// set (`[user_set]`); else the maker's recommendation, then (with `[use_model_max]`) the model's largest
/// reply, then `[default]`. The result never exceeds the model's largest reply nor what is left of the
/// context window (the model's, else the hint's) after `[prompt_tokens]`, with a floor of 256.
#[allow(clippy::too_many_arguments)]
pub fn resolve_max_tokens(
    model_setting: Option<u32>,
    user_set: Option<u32>,
    default: u32,
    hint: Option<&ModelHint>,
    max_output: u32,
    context: u32,
    prompt_tokens: u64,
    use_model_max: bool,
) -> u32 {
    let own = (use_model_max && max_output > 0).then_some(max_output);
    let mut tokens = model_setting.or(user_set).or_else(|| hint.and_then(|h| h.max_tokens)).or(own).unwrap_or(default);
    if max_output > 0 && tokens > max_output {
        tokens = max_output;
    }
    let window = if context > 0 { Some(context) } else { hint.and_then(|h| h.context_tokens) };
    if let Some(w) = window.filter(|w| *w > 0) {
        let room = (w as u64).saturating_sub(prompt_tokens + MARGIN).max(FLOOR);
        if tokens as u64 > room {
            tokens = room as u32;
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families_and_hints() {
        assert_eq!(family_of("deepseek-v4-flash"), ModelFamily::Deepseek);
        assert_eq!(family_of("zai-org/GLM-5.3"), ModelFamily::Glm);
        assert_eq!(family_of("glm-4.6"), ModelFamily::Glm);
        assert_eq!(family_of("gpt-4o"), ModelFamily::Other);
        assert_eq!(hint_of("DeepSeek-V4.1-Flash-1017").unwrap().max_tokens, Some(262_144));
        assert!(hint_of("deepseek-chat").is_none());
        assert_eq!(hint_of("glm-5").unwrap().top_p, Some(0.95));
        assert!(hint_of("glm-4.6").is_none());
    }

    #[test]
    fn max_tokens_follow_the_order_and_fit_the_window() {
        let h = hint_of("glm-5").unwrap();
        assert_eq!(resolve_max_tokens(None, None, 8192, Some(&h), 0, 0, 0, false), 128_000);
        assert_eq!(resolve_max_tokens(Some(100), Some(9000), 8192, Some(&h), 0, 0, 0, false), 100);
        assert_eq!(resolve_max_tokens(None, Some(9000), 8192, Some(&h), 0, 0, 0, false), 9000);
        assert_eq!(resolve_max_tokens(None, None, 8192, None, 32_000, 0, 0, true), 32_000);
        assert_eq!(resolve_max_tokens(None, None, 8192, None, 4000, 0, 0, false), 4000);
        // a full window still leaves the floor
        assert_eq!(resolve_max_tokens(None, None, 8192, None, 0, 10_000, 9_900, false), 256);
        assert_eq!(resolve_max_tokens(None, None, 8192, None, 0, 10_000, 1_000, false), 8192);
    }
}
