//! The provider presets as the command line shows and saves them.
//!
//! The presets are shared with the app (`spec/presets.json`), whose names are written for its
//! Japanese screens. The command line speaks English, so the one Japanese part of those names, the
//! note that the server runs on this computer, is put in English here. The app keeps its own names.

use crate::provider::{self, ProviderConfig};

/// `（この端末）` in a shared preset name, and what the command line says instead.
const THIS_DEVICE: (&str, &str) = ("（この端末）", " (this device)");

/// A preset name in English.
pub fn english_name(name: &str) -> String {
    name.replace(THIS_DEVICE.0, THIS_DEVICE.1)
}

/// The shared presets, with their names in English.
pub fn presets() -> Vec<ProviderConfig> {
    provider::presets()
        .into_iter()
        .map(|mut p| {
            p.name = english_name(&p.name);
            p
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_presets_are_named_in_english() {
        let all = presets();
        let name = |id: &str| all.iter().find(|p| p.id == id).unwrap().name.clone();
        assert_eq!(name("ollama"), "Ollama (this device)");
        assert_eq!(name("llamacpp"), "llama.cpp server (this device)");
        assert_eq!(name("openai"), "OpenAI");
        // nothing outside ASCII is left in any name the command line shows
        assert!(all.iter().all(|p| p.name.is_ascii()), "{:?}", all.iter().map(|p| &p.name).collect::<Vec<_>>());
    }
}
