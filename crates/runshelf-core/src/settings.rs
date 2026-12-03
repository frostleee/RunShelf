use crate::{
    model::{validate_value, ToolPackage, SCHEMA_VERSION},
    Error, Result,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageSettings {
    pub schema_version: u32,
    #[serde(default)]
    pub values: BTreeMap<String, Value>,
    #[serde(default)]
    pub env_values: BTreeMap<String, String>,
    #[serde(default)]
    pub secret_refs: BTreeMap<String, String>,
}
impl Default for PackageSettings {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            values: BTreeMap::new(),
            env_values: BTreeMap::new(),
            secret_refs: BTreeMap::new(),
        }
    }
}
pub trait PackageSettingsStore {
    fn load(&self, package: &ToolPackage) -> Result<PackageSettings>;
    fn save(&self, package: &ToolPackage, settings: &PackageSettings) -> Result<()>;
}
#[derive(Debug, Clone)]
pub struct JsonSettingsStore {
    root: PathBuf,
}
impl JsonSettingsStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn path(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        Ok(self.root.join("packages").join(id).join("settings.json"))
    }
}
pub fn validate_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::Validation("Некорректный ID пакета".into()));
    }
    Ok(())
}
fn validate_settings(package: &ToolPackage, settings: &PackageSettings) -> Result<()> {
    if settings.schema_version != SCHEMA_VERSION {
        return Err(Error::Validation("Неподдерживаемая версия настроек".into()));
    }
    for (name, value) in &settings.values {
        let field = package
            .fields
            .iter()
            .find(|f| f.name == *name)
            .ok_or_else(|| Error::Validation("Неизвестный параметр настроек".into()))?;
        validate_value(field, value)?;
    }
    for name in settings.env_values.keys() {
        if !package
            .env_fields
            .iter()
            .any(|f| f.name == *name && !f.secret)
        {
            return Err(Error::Validation(
                "Секрет или неизвестная переменная не может храниться в JSON".into(),
            ));
        }
    }
    for (name, reference) in &settings.secret_refs {
        if !package
            .env_fields
            .iter()
            .any(|f| f.name == *name && f.secret)
            || *reference != crate::secret_reference(&package.id, name)?
        {
            return Err(Error::Validation("Некорректная ссылка на секрет".into()));
        }
    }
    Ok(())
}
impl PackageSettingsStore for JsonSettingsStore {
    fn load(&self, package: &ToolPackage) -> Result<PackageSettings> {
        let path = self.path(&package.id)?;
        let settings = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => PackageSettings::default(),
            Err(e) => return Err(e.into()),
        };
        validate_settings(package, &settings)?;
        Ok(settings)
    }
    fn save(&self, package: &ToolPackage, settings: &PackageSettings) -> Result<()> {
        validate_settings(package, settings)?;
        atomic_json(&self.path(&package.id)?, settings)
    }
}
/// Same-directory temporary file, fsync, atomic replace; no partially written JSON.
pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::Validation("Нет каталога для записи".into()))?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    serde_json::to_writer_pretty(&mut tmp, value)?;
    tmp.write_all(b"\n")?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| Error::Io(e.error))?;
    #[cfg(unix)]
    fs::File::open(parent)?.sync_all()?;
    Ok(())
}
