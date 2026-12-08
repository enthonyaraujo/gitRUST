//! Credentials held by native operating-system vaults.
#![allow(missing_docs)]

use gitrust_core::secrets::SecretString;
use zeroize::Zeroizing;

type VaultRecords = Vec<(u64, Zeroizing<Vec<u8>>)>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialError {
    Unavailable,
    Invalid,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CredentialVault;

#[cfg(target_os = "linux")]
mod linux {
    use super::{CredentialError as Error, CredentialVault, SecretString, VaultRecords, Zeroizing};
    use gitrust_core::github::AuthMethod;
    use secret_service::{EncryptionType, blocking::SecretService};
    use std::collections::HashMap;

    fn connect() -> Result<SecretService<'static>, Error> {
        SecretService::connect(EncryptionType::Dh).map_err(|_| Error::Unavailable)
    }

    fn attributes(client: &str, method: AuthMethod) -> HashMap<&str, &str> {
        HashMap::from([
            ("application", "gitRUST"),
            (
                "provider",
                match method {
                    AuthMethod::Device => "github.com",
                    AuthMethod::Browser => "github.com OAuth App",
                    AuthMethod::Pat => "github.com Personal Access Token",
                },
            ),
            ("client_id", client),
        ])
    }

    impl CredentialVault {
        /// Read the provisioned developer secret. Its namespace excludes session records.
        ///
        /// # Errors
        /// Returns an error if the entry is inaccessible, ambiguous or malformed.
        pub fn oauth_client_secret(self, client: &str) -> Result<SecretString, Error> {
            let service = connect()?;
            let items = service
                .search_items(HashMap::from([
                    ("application", "gitRUST"),
                    ("provider", "github.com OAuth client"),
                    ("client_id", client),
                ]))
                .map_err(|_| Error::Unavailable)?;
            let mut found = items.unlocked.iter().chain(&items.locked);
            let item = found.next().ok_or(Error::Unavailable)?;
            if found.next().is_some() {
                return Err(Error::Invalid);
            }
            if !items.locked.is_empty() {
                item.unlock().map_err(|_| Error::Unavailable)?;
            }
            let data = Zeroizing::new(item.get_secret().map_err(|_| Error::Unavailable)?);
            let secret = std::str::from_utf8(&data).map_err(|_| Error::Invalid)?;
            if !(16..=1024).contains(&secret.len())
                || !secret
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            {
                return Err(Error::Invalid);
            }
            Ok(secret.into())
        }

        /// Read unlocked sessions. Locked items remain in the OS vault.
        ///
        /// # Errors
        /// Returns `Unavailable` if the native service cannot be reached.
        pub fn load(self, client: &str, method: AuthMethod) -> Result<VaultRecords, Error> {
            self.load_with_prompt(client, method, true)
        }

        /// Restore sessions with optional explicit vault unlock.
        ///
        /// # Errors
        /// Returns an error if the vault is unavailable or a requested unlock fails.
        pub fn load_with_prompt(
            self,
            client: &str,
            method: AuthMethod,
            interactive: bool,
        ) -> Result<VaultRecords, Error> {
            let service = connect()?;
            let items = service
                .search_items(attributes(client, method))
                .map_err(|_| Error::Unavailable)?;
            if interactive && !items.locked.is_empty() {
                service
                    .unlock_all(&items.locked.iter().collect::<Vec<_>>())
                    .map_err(|_| Error::Unavailable)?;
            }
            let mut output = Vec::new();
            let unlocked = items
                .unlocked
                .into_iter()
                .chain(items.locked.into_iter().filter(|_| interactive));
            for item in unlocked.take(32) {
                let attrs = item.get_attributes().map_err(|_| Error::Unavailable)?;
                let Some(id) = attrs.get("account").and_then(|id| id.parse().ok()) else {
                    continue;
                };
                let data = Zeroizing::new(item.get_secret().map_err(|_| Error::Unavailable)?);
                if data.len() <= 32 * 1024 {
                    output.push((id, data));
                }
            }
            Ok(output)
        }

        /// Write an entire session atomically under its app and account identity.
        ///
        /// # Errors
        /// Returns `Unavailable` if the native service cannot store the item.
        pub fn store(
            self,
            client: &str,
            method: AuthMethod,
            id: u64,
            record: &[u8],
        ) -> Result<(), Error> {
            if record.len() > 32 * 1024 {
                return Err(Error::Invalid);
            }
            let service = connect()?;
            let collection = service
                .get_default_collection()
                .map_err(|_| Error::Unavailable)?;
            if collection.is_locked().map_err(|_| Error::Unavailable)? {
                collection.unlock().map_err(|_| Error::Unavailable)?;
            }
            let account = id.to_string();
            let mut attrs = attributes(client, method);
            attrs.insert("account", &account);
            collection
                .create_item(
                    "gitRUST GitHub session",
                    attrs,
                    record,
                    true,
                    "application/octet-stream",
                )
                .map_err(|_| Error::Unavailable)?;
            Ok(())
        }

        /// Remove the specified account's matching secrets from the device.
        ///
        /// # Errors
        /// Returns `Unavailable` if the service cannot delete the item.
        pub fn remove(self, client: &str, method: AuthMethod, id: u64) -> Result<(), Error> {
            let service = connect()?;
            let account = id.to_string();
            let mut attrs = attributes(client, method);
            attrs.insert("account", &account);
            let items = service
                .search_items(attrs)
                .map_err(|_| Error::Unavailable)?;
            if !items.locked.is_empty() {
                service
                    .unlock_all(&items.locked.iter().collect::<Vec<_>>())
                    .map_err(|_| Error::Unavailable)?;
            }
            for item in items.unlocked.into_iter().chain(items.locked) {
                item.delete().map_err(|_| Error::Unavailable)?;
            }
            Ok(())
        }

        /// Remove every credential entry stored by `gitRUST` from the OS secret vault.
        ///
        /// # Errors
        /// Returns `Unavailable` if the native Secret Service cannot be reached.
        pub fn purge_all(
            self,
            _device_clients: &[&str],
            _browser_clients: &[&str],
        ) -> Result<usize, Error> {
            let service = connect()?;
            let items = service
                .search_items(HashMap::from([("application", "gitRUST")]))
                .map_err(|_| Error::Unavailable)?;
            if !items.locked.is_empty() {
                let _ = service.unlock_all(&items.locked.iter().collect::<Vec<_>>());
            }
            let mut removed = 0usize;
            for item in items.unlocked.into_iter().chain(items.locked) {
                if item.delete().is_ok() {
                    removed += 1;
                }
            }
            Ok(removed)
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl CredentialVault {
    pub fn oauth_client_secret(self, _client: &str) -> Result<SecretString, CredentialError> {
        Err(CredentialError::Unavailable)
    }

    pub fn load(
        self,
        _client: &str,
        _method: gitrust_core::github::AuthMethod,
    ) -> Result<VaultRecords, CredentialError> {
        Err(CredentialError::Unavailable)
    }

    pub fn load_with_prompt(
        self,
        client: &str,
        method: gitrust_core::github::AuthMethod,
        _interactive: bool,
    ) -> Result<VaultRecords, CredentialError> {
        self.load(client, method)
    }

    pub fn store(
        self,
        _client: &str,
        _method: gitrust_core::github::AuthMethod,
        _id: u64,
        _record: &[u8],
    ) -> Result<(), CredentialError> {
        Err(CredentialError::Unavailable)
    }

    pub fn remove(
        self,
        _client: &str,
        _method: gitrust_core::github::AuthMethod,
        _id: u64,
    ) -> Result<(), CredentialError> {
        Err(CredentialError::Unavailable)
    }

    pub fn purge_all(
        self,
        _device_clients: &[&str],
        _browser_clients: &[&str],
    ) -> Result<usize, CredentialError> {
        Err(CredentialError::Unavailable)
    }
}

#[cfg(any(target_os = "macos", windows))]
mod native {
    use super::{CredentialError as Error, CredentialVault, SecretString, VaultRecords, Zeroizing};
    use gitrust_core::github::AuthMethod;
    use keyring::{Entry, Error as KeyringError};

    fn scope(client: &str, method: AuthMethod) -> String {
        let kind = match method {
            AuthMethod::Device => "device",
            AuthMethod::Browser => "browser",
            AuthMethod::Pat => "personal",
        };
        format!("io.gitrust.github.{kind}.{client}")
    }

    fn entry(service: &str, name: &str) -> Result<Entry, Error> {
        Entry::new(service, name).map_err(|_| Error::Unavailable)
    }

    fn read(vault: &Entry) -> Result<Option<Zeroizing<Vec<u8>>>, Error> {
        match vault.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(_) => Err(Error::Unavailable),
        }
    }

    fn accounts(index: &Entry) -> Result<Vec<u64>, Error> {
        let Some(bytes) = read(index)? else {
            return Ok(Vec::new());
        };
        let (chunks, tail) = bytes.as_chunks::<8>();
        if chunks.len() > 32 || !tail.is_empty() {
            return Err(Error::Invalid);
        }
        Ok(chunks.iter().copied().map(u64::from_le_bytes).collect())
    }

    fn save_index(index: &Entry, ids: &[u64]) -> Result<(), Error> {
        let bytes = ids
            .iter()
            .flat_map(|id| id.to_le_bytes())
            .collect::<Vec<_>>();
        index.set_secret(&bytes).map_err(|_| Error::Unavailable)
    }

    impl CredentialVault {
        pub fn oauth_client_secret(self, client: &str) -> Result<SecretString, Error> {
            let native = entry("io.gitrust.oauth-client", client)?;
            let value = read(&native)?.ok_or(Error::Unavailable)?;
            let value = std::str::from_utf8(&value).map_err(|_| Error::Invalid)?;
            if value.is_empty()
                || value.len() > 512
                || !value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
            {
                return Err(Error::Invalid);
            }
            Ok(value.into())
        }

        pub fn load(self, client: &str, method: AuthMethod) -> Result<VaultRecords, Error> {
            self.load_with_prompt(client, method, true)
        }

        pub fn load_with_prompt(
            self,
            client: &str,
            method: AuthMethod,
            interactive: bool,
        ) -> Result<VaultRecords, Error> {
            // Keychain may present system UI for reads. Only an explicit reload
            // triggers a read on macOS.
            if cfg!(target_os = "macos") && !interactive {
                return Ok(Vec::new());
            }
            let service = scope(client, method);
            let index = entry(&service, "accounts")?;
            let mut records = Vec::new();
            for id in accounts(&index)? {
                if let Some(secret) = read(&entry(&service, &id.to_string())?)? {
                    records.push((id, secret));
                }
            }
            Ok(records)
        }

        pub fn store(
            self,
            client: &str,
            method: AuthMethod,
            id: u64,
            record: &[u8],
        ) -> Result<(), Error> {
            if record.len() > 32 * 1024 {
                return Err(Error::Invalid);
            }
            let service = scope(client, method);
            let index = entry(&service, "accounts")?;
            let mut ids = accounts(&index)?;
            if !ids.contains(&id) {
                if ids.len() >= 32 {
                    return Err(Error::Invalid);
                }
                ids.push(id);
                save_index(&index, &ids)?;
            }
            entry(&service, &id.to_string())?
                .set_secret(record)
                .map_err(|_| Error::Unavailable)
        }

        pub fn remove(self, client: &str, method: AuthMethod, id: u64) -> Result<(), Error> {
            let service = scope(client, method);
            let index = entry(&service, "accounts")?;
            let mut ids = accounts(&index)?;
            match entry(&service, &id.to_string())?.delete_credential() {
                Ok(()) | Err(KeyringError::NoEntry) => {}
                Err(_) => return Err(Error::Unavailable),
            }
            ids.retain(|other| *other != id);
            save_index(&index, &ids)
        }

        pub fn purge_all(
            self,
            device_clients: &[&str],
            browser_clients: &[&str],
        ) -> Result<usize, Error> {
            use gitrust_core::github::PAT_NAMESPACE;

            let purge_scope = |client: &str, method: AuthMethod| -> usize {
                if client.is_empty() {
                    return 0;
                }
                let service = scope(client, method);
                let Ok(index) = entry(&service, "accounts") else {
                    return 0;
                };
                let mut count = 0usize;
                if let Ok(ids) = accounts(&index) {
                    for id in ids {
                        if let Ok(item) = entry(&service, &id.to_string())
                            && item.delete_credential().is_ok()
                        {
                            count += 1;
                        }
                    }
                }
                if index.delete_credential().is_ok() {
                    count += 1;
                }
                count
            };
            let mut removed = 0usize;
            for client in device_clients {
                removed += purge_scope(client, AuthMethod::Device);
            }
            for client in browser_clients {
                removed += purge_scope(client, AuthMethod::Browser);
                if !client.is_empty()
                    && let Ok(secret) = entry("io.gitrust.oauth-client", client)
                    && secret.delete_credential().is_ok()
                {
                    removed += 1;
                }
            }
            removed += purge_scope(PAT_NAMESPACE, AuthMethod::Pat);
            Ok(removed)
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use gitrust_core::github::AuthMethod::{Browser, Device};

    #[test]
    #[ignore = "run inside an isolated D-Bus session with a disposable Secret Service collection"]
    fn encrypted_secret_service_sessions_are_isolated_and_removable() {
        assert_eq!(
            std::env::var("GITRUST_TEST_DISPOSABLE_VAULT").as_deref(),
            Ok("1")
        );
        let vault = CredentialVault;
        let unpack = |records: VaultRecords| {
            records
                .iter()
                .map(|(id, value)| (*id, value.to_vec()))
                .collect::<Vec<_>>()
        };
        let client = "stage07VaultFixture";
        let other = "otherAppVaultFixture";
        vault
            .store(client, Device, 100, b"fixture-one")
            .expect("store first account");
        vault
            .store(client, Device, 200, b"fixture-two")
            .expect("store second account");
        vault
            .store(other, Device, 100, b"other-fixture")
            .expect("store other app");
        vault
            .store(client, Browser, 100, b"browser-session")
            .expect("different kind");
        assert_eq!(
            unpack(vault.load(client, Browser).expect("browser records")),
            [(100, b"browser-session".to_vec())]
        );
        let found = unpack(vault.load(client, Device).expect("read accounts"));
        assert!(found.contains(&(100, b"fixture-one".to_vec())));
        assert!(found.contains(&(200, b"fixture-two".to_vec())));
        assert_eq!(found.len(), 2);
        vault
            .store(client, Device, 100, b"rotated-fixture")
            .expect("rotate pair");
        assert_eq!(
            vault
                .load(client, Device)
                .expect("read rotated")
                .iter()
                .find(|(id, _)| *id == 100)
                .map(|(_, body)| body.as_slice()),
            Some(&b"rotated-fixture"[..])
        );
        vault
            .remove(client, Device, 100)
            .expect("remove first account");
        assert_eq!(
            unpack(vault.load(client, Device).expect("remaining account")),
            [(200, b"fixture-two".to_vec())]
        );
        assert_eq!(
            unpack(vault.load(other, Device).expect("other app")),
            [(100, b"other-fixture".to_vec())]
        );
        vault
            .remove(client, Device, 200)
            .expect("remove second account");
        vault.remove(other, Device, 100).expect("remove other app");
        vault
            .remove(client, Browser, 100)
            .expect("remove browser record");
        vault
            .store(client, Device, 300, b"locked fixture")
            .expect("store locked test record");
        let service =
            secret_service::blocking::SecretService::connect(secret_service::EncryptionType::Dh)
                .expect("disposable service");
        service
            .get_default_collection()
            .expect("disposable collection")
            .lock()
            .expect("lock collection");
        assert_eq!(
            vault
                .load_with_prompt(client, Device, false)
                .expect("startup does not unlock")
                .len(),
            0
        );
    }
}
