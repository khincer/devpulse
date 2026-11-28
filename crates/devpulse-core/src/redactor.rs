use std::{cmp::Reverse, fmt};

use zeroize::Zeroizing;

const REDACTED: &str = "[REDACTED]";

#[derive(Default)]
pub struct SecretRedactor {
    longest_first: Vec<Zeroizing<String>>,
}

impl SecretRedactor {
    pub fn new(secrets: impl IntoIterator<Item = String>) -> Self {
        let mut longest_first = secrets
            .into_iter()
            .filter(|secret| !secret.is_empty())
            .map(Zeroizing::new)
            .collect::<Vec<_>>();
        longest_first.sort_unstable_by_key(|secret| Reverse(secret.len()));
        Self { longest_first }
    }

    /// Redacts a complete message. Pass multiline output before splitting it into lines.
    pub fn redact(&self, message: &str) -> String {
        if self.longest_first.is_empty() {
            return message.to_owned();
        }

        let mut output = String::new();
        let mut redacted_until = 0;
        for (offset, _) in message.char_indices() {
            let Some(matched) = self
                .longest_first
                .iter()
                .find(|secret| message[offset..].starts_with(secret.as_str()))
            else {
                continue;
            };

            // Continue scanning inside matches so overlapping values extend the masked span.
            if offset >= redacted_until {
                output.push_str(&message[redacted_until..offset]);
                output.push_str(REDACTED);
            }
            redacted_until = redacted_until.max(offset + matched.len());
        }
        output.push_str(&message[redacted_until..]);
        output
    }
}

impl fmt::Debug for SecretRedactor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SecretRedactor")
            .finish_non_exhaustive()
    }
}
