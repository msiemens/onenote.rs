//! Passwords for password-protected sections.
//!
//! OneNote can protect a section with a password. The parser asks a
//! [`PasswordProvider`] for the password only when it finds such a section;
//! see [`Parser::with_password_provider`](crate::Parser::with_password_provider).

use std::fmt;
use zeroize::Zeroizing;

/// A section password.
///
/// The memory holding the password is zeroed when the value is dropped.
#[derive(Clone)]
pub struct Password(Zeroizing<String>);

impl Password {
    /// Create a password from a string.
    pub fn new(password: impl Into<String>) -> Self {
        Self(Zeroizing::new(password.into()))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<String> for Password {
    fn from(password: String) -> Self {
        Self::new(password)
    }
}

impl From<&str> for Password {
    fn from(password: &str) -> Self {
        Self::new(password)
    }
}

impl fmt::Debug for Password {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Password(..)")
    }
}

/// Describes the section the parser needs a password for.
#[derive(Debug)]
#[non_exhaustive]
pub struct PasswordRequest<'a> {
    /// The path or file name of the section, as it was passed to the parser.
    pub file: &'a str,

    /// How many incorrect passwords were already supplied for this section in
    /// the current parse. `0` for the first request.
    pub attempt: u32,
}

/// Supplies passwords for password-protected sections.
///
/// The parser calls [`PasswordProvider::password`] only when it finds a
/// password-protected section. If the returned password is incorrect, the
/// parser calls it again with [`PasswordRequest::attempt`] incremented, so an
/// interactive caller can prompt again. Returning `None` gives up: the section
/// then fails with [`PasswordRequired`](crate::errors::ErrorKind::PasswordRequired)
/// if no password was supplied, or with
/// [`IncorrectPassword`](crate::errors::ErrorKind::IncorrectPassword) otherwise.
///
/// A provider that keeps returning incorrect passwords keeps the parse going
/// forever: it must eventually return `None`.
///
/// Any closure taking a [`PasswordRequest`] and returning an
/// `Option<Password>` is a provider.
pub trait PasswordProvider: Send + Sync {
    /// Returns the password for the requested section, or `None` to give up.
    fn password(&self, request: &PasswordRequest<'_>) -> Option<Password>;
}

impl<F> PasswordProvider for F
where
    F: Fn(&PasswordRequest<'_>) -> Option<Password> + Send + Sync,
{
    fn password(&self, request: &PasswordRequest<'_>) -> Option<Password> {
        self(request)
    }
}

/// Supplies the same password once for every section.
pub(crate) struct FixedPassword(pub(crate) Password);

impl PasswordProvider for FixedPassword {
    fn password(&self, request: &PasswordRequest<'_>) -> Option<Password> {
        (request.attempt == 0).then(|| self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{FixedPassword, Password, PasswordProvider, PasswordRequest};

    #[test]
    fn fixed_password_is_supplied_only_on_the_first_attempt() {
        let provider = FixedPassword(Password::new("secret"));

        let first = provider.password(&PasswordRequest {
            file: "Section.one",
            attempt: 0,
        });
        let retry = provider.password(&PasswordRequest {
            file: "Section.one",
            attempt: 1,
        });

        assert_eq!(first.unwrap().as_str(), "secret");
        assert!(retry.is_none());
    }

    #[test]
    fn password_debug_output_hides_the_password() {
        let password = Password::new("secret");

        assert_eq!(format!("{password:?}"), "Password(..)");
    }
}
