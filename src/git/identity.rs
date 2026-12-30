//! Name and e-mail that Git writes in every commit.

use super::command;
use anyhow::{Result, ensure};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

impl Identity {
    /// The one of the user for every repository, with nothing in place of what is missing.
    pub fn read() -> Self {
        let get = |key: &str| -> String {
            command::read(&std::env::temp_dir(), &["config", "--global", "--get", key])
                .map(|value| String::from_utf8_lossy(&value).trim().to_owned())
                .unwrap_or_default()
        };
        Self { name: get("user.name"), email: get("user.email") }
    }

    /// Git drops the characters that it writes around the address.
    pub fn check(&self) -> Result<()> {
        let is_clean = |text: &str| !text.contains(['<', '>', '\n']);
        ensure!(!self.name.trim().is_empty() && is_clean(&self.name), "Write your name");
        let is_address: bool = self.email.split_once('@').is_some_and(|(name, server)| !name.is_empty() && !server.is_empty());
        ensure!(is_address && is_clean(&self.email) && !self.email.contains(char::is_whitespace), "Write your e-mail address");
        Ok(())
    }

    /// Keeps it for every repository.
    pub fn save(&self) -> Result<()> {
        self.check()?;
        for (key, value) in [("user.name", self.name.trim()), ("user.email", self.email.trim())] {
            command::run(&std::env::temp_dir(), &["config", "--global", key, value])?;
        }
        Ok(())
    }

    pub fn is_known(&self) -> bool {
        !self.name.is_empty() && !self.email.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_identity_needs_a_name_and_an_address() {
        let is_valid = |name: &str, email: &str| Identity { name: name.into(), email: email.into() }.check().is_ok();
        assert!(is_valid("Zoé Martin", "zoe@example.com"));
        assert!(!is_valid(" ", "zoe@example.com"));
        for email in ["", "zoe", "@example.com", "zoe@", "zoe @example.com", "<zoe@example.com>"] {
            assert!(!is_valid("Zoé", email), "{email}");
        }
    }
}
