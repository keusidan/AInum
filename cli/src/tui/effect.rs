//! What the screen asks the outside world to do. Key handling is a pure function: it changes the
//! screen's own state and returns these; the event loop carries them out.

use serde_json::Value;

use super::bridge::Scope;
use super::share::GrantAction;
use crate::settings::PermissionMode;

/// A secret on its way to the secret store. It prints as `***` so it cannot end up in a log, a
/// test failure message or a transcript by accident.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send(String),
    /// a message for the model while its reply runs: read at the next break between tool rounds
    Steer(String),
    Slash(String),
    Shell(String),
    SetModel {
        model: String,
        save: bool,
    },
    SetMode(PermissionMode),
    /// a step of `/effort` (Ctrl+T)
    SetEffort(&'static str),
    SetSetting {
        key: String,
        value: Value,
        scope: Scope,
    },
    Resume(String),
    ReloadProviders,
    Revoke(String),
    /// take what "always" saved out of the user's settings file
    RemoveSaved(String),
    /// stop the running reply
    CancelReply,
    /// tell the terminal (the bell or a desktop notification): the bytes to write between two frames
    Notify(String),
    /// put text on the clipboard through the terminal: the `OSC 52` sequence to write between two frames
    Copy(String),
    /// open an address (a page the model showed) in the browser
    Open(String),
    Quit,
    /// ask the provider's `/models` (a test, and the list of models)
    Probe(String),
    /// the model screen's Ctrl+R: read every provider's model list again
    RefetchModelLists,
    AddProvider {
        id: String,
        url: String,
        key: Secret,
    },
    EditProvider {
        id: String,
        url: String,
        key: Option<Secret>,
    },
    /// remove a provider of the user's settings file, with its key
    RemoveProvider(String),
    AddModel {
        provider: String,
        model: String,
        context: Option<u64>,
        max_output: Option<u64>,
    },
    LoadSessions,
    /// delete a saved session (its file and folder) for good, then list the sessions again
    DeleteSession(String),
    LoadFiles,
    SetMouse(bool),
    /// read the sharing state again
    ShareRefresh,
    /// start (true) or stop (false) the sharing agent inside this screen
    ShareServe(bool),
    /// approve a request: `form` is `None` for the template as it is
    ShareApprove {
        request_id: String,
        form: Option<String>,
    },
    ShareDeny {
        request_id: String,
        block: bool,
    },
    ShareGrant {
        grant_id: String,
        action: GrantAction,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_never_prints_its_value() {
        let e = Effect::AddProvider { id: "p".into(), url: "https://x.test/v1".into(), key: Secret::new("sk-very-secret") };
        let shown = format!("{e:?} {:?}", Secret::new("sk-very-secret"));
        assert!(!shown.contains("sk-very-secret"), "{shown}");
        assert!(shown.contains("***"));
        assert_eq!(Secret::new("a").expose(), "a");
    }
}
