//! Keeps API keys out of the conversation view.

use crate::provider_setup::find_provider;

/// Shown instead of a secret. Its width does not reveal the key length.
pub(crate) const MASK: &str = "••••••••";

/// Shorter values are not replaced, because they would match ordinary words.
const MIN_SECRET_LEN: usize = 8;

/// Commands whose arguments carry an API key.
pub(crate) const KEY_COMMANDS: &[&str] = &["/key", "/auth", "/add-provider"];

/// True for a key command, including a mistyped one such as `/key=sk-...`.
pub(crate) fn is_key_command(line: &str) -> bool {
    let lower = line.trim_start().to_ascii_lowercase();
    KEY_COMMANDS.iter().any(|name| lower.starts_with(name))
}

/// The text to show for a key command. Only an exact command name and a known
/// provider are repeated; everything else may be the key and is masked.
pub(crate) fn mask_key_command(line: &str) -> String {
    let mut words = line.split_whitespace();
    let first = words.next().unwrap_or_default();
    let lower = first.to_ascii_lowercase();
    let Some(command) = KEY_COMMANDS.iter().find(|name| lower == **name) else {
        return format!("/key {MASK}");
    };

    let mut shown = command.to_string();
    let Some(second) = words.next() else {
        return shown;
    };
    let provider = find_provider(second);
    if let Some(choice) = provider {
        shown.push(' ');
        shown.push_str(choice.id);
    }
    if provider.is_none() || words.next().is_some() {
        shown.push(' ');
        shown.push_str(MASK);
    }
    shown
}

/// Every key seen during the session, so that error messages and command
/// output cannot echo one back.
#[derive(Default)]
pub(crate) struct Secrets(Vec<String>);

impl Secrets {
    pub(crate) fn remember(&mut self, secret: &str) {
        let secret = secret.trim();
        if secret.len() >= MIN_SECRET_LEN && !self.0.iter().any(|known| known == secret) {
            self.0.push(secret.to_string());
            // Longest first, so a key containing another is replaced whole.
            self.0.sort_by_key(|known| std::cmp::Reverse(known.len()));
        }
    }

    pub(crate) fn redact(&self, text: String) -> String {
        self.0.iter().fold(text, |text, secret| {
            if text.contains(secret.as_str()) {
                text.replace(secret.as_str(), MASK)
            } else {
                text
            }
        })
    }
}
