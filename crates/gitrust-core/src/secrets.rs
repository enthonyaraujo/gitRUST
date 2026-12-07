//! Owned text credentials that clear their allocations when dropped.

use std::{
    fmt,
    ops::{Deref, DerefMut},
};

/// A redacted, zeroizing buffer for credentials shared across the workspace.
#[derive(Clone, Default)]
pub struct SecretString(zeroize::Zeroizing<String>);

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self(zeroize::Zeroizing::new(value))
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        value.to_owned().into()
    }
}

impl Deref for SecretString {
    type Target = String;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for SecretString {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<private>)")
    }
}
