use crate::{settings::validate_id, valid_name, Error, Result};
use std::fmt;

/// Intentionally not Serialize/Clone/Display; Debug never exposes the value.
pub struct SecretValue(String);
impl SecretValue {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretValue([REDACTED])")
    }
}
impl Drop for SecretValue {
    fn drop(&mut self) {
        // Best effort: process/OS buffers cannot be guaranteed to be erased.
        unsafe {
            self.0.as_bytes_mut().fill(0);
        }
    }
}
pub trait SecretStore: Send + Sync {
    fn get(&self, package_id: &str, name: &str) -> Result<Option<SecretValue>>;
    fn set(&self, package_id: &str, name: &str, value: &str) -> Result<String>;
    fn delete(&self, package_id: &str, name: &str) -> Result<()>;
}
pub fn secret_reference(package_id: &str, name: &str) -> Result<String> {
    validate_id(package_id)?;
    if !valid_name(name) {
        return Err(Error::Validation("Некорректное имя секрета".into()));
    }
    Ok(format!("runshelf:{package_id}:{name}"))
}
#[derive(Debug, Default)]
pub struct OsSecretStore;
impl OsSecretStore {
    pub fn new() -> Self {
        Self
    }
    fn entry(&self, package_id: &str, name: &str) -> Result<keyring::Entry> {
        keyring::Entry::new("app.runshelf", &secret_reference(package_id, name)?)
            .map_err(|_| Error::Secret("Не удалось открыть хранилище системы".into()))
    }
}
impl SecretStore for OsSecretStore {
    fn get(&self, package_id: &str, name: &str) -> Result<Option<SecretValue>> {
        match self.entry(package_id, name)?.get_password() {
            Ok(value) => Ok(Some(SecretValue::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(Error::Secret(
                "Откройте хранилище ОС или введите секрет только для этого запуска".into(),
            )),
        }
    }
    fn set(&self, package_id: &str, name: &str, value: &str) -> Result<String> {
        self.entry(package_id, name)?
            .set_password(value)
            .map_err(|_| {
                Error::Secret(
                    "Секрет не сохранён. Можно использовать его только для текущего запуска".into(),
                )
            })?;
        secret_reference(package_id, name)
    }
    fn delete(&self, package_id: &str, name: &str) -> Result<()> {
        match self.entry(package_id, name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(Error::Secret(
                "Не удалось удалить секрет из хранилища ОС".into(),
            )),
        }
    }
}
