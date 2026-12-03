use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runtime {
    Node,
    Python,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    String,
    Number,
    Boolean,
    Select,
    File,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FormField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    pub kind: FieldKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub default: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DependencySpec {
    #[serde(default)]
    pub npm: bool,
    #[serde(default)]
    pub requirements: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolPackage {
    pub schema_version: u32,
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub runtime: Runtime,
    pub entry: PathBuf,
    #[serde(default)]
    pub fields: Vec<FormField>,
    #[serde(default)]
    pub env_fields: Vec<EnvField>,
    #[serde(default)]
    pub dependencies: DependencySpec,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedPackage {
    pub package: ToolPackage,
    pub path: PathBuf,
}

/// Structured output is separate from stdout/stderr. Rendering is a later stage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredResult {
    pub schema_version: u32,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub metrics: BTreeMap<String, Value>,
    #[serde(default)]
    pub table: Option<ResultTable>,
    #[serde(default)]
    pub files: Vec<PathBuf>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResultTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_alphabetic() || (i > 0 && b.is_ascii_digit()))
}
pub fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.to_string_lossy().contains('\\')
        && !path.to_string_lossy().contains(':')
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}
pub fn validate_package(package: &ToolPackage, root: &Path) -> Result<()> {
    if package.schema_version != SCHEMA_VERSION {
        return Err(Error::Validation("Неподдерживаемая версия пакета".into()));
    }
    if package.name.trim().is_empty() {
        return Err(Error::Validation("У пакета нет названия".into()));
    }
    for path in std::iter::once(&package.entry).chain(package.dependencies.requirements.iter()) {
        if !safe_relative(path) || !root.join(path).is_file() {
            return Err(Error::Validation(
                "Точка входа или файл зависимостей вне пакета либо отсутствует".into(),
            ));
        }
    }
    let mut names = std::collections::BTreeSet::new();
    for f in &package.fields {
        if !valid_name(&f.name) || !names.insert(&f.name) {
            return Err(Error::Validation(
                "Некорректное или повторяющееся имя поля".into(),
            ));
        }
        if f.kind == FieldKind::Select && f.options.is_empty() {
            return Err(Error::Validation("У поля выбора нет вариантов".into()));
        }
        if let Some(value) = &f.default {
            validate_value(f, value)?;
        }
    }
    let mut env_names = std::collections::BTreeSet::new();
    for f in &package.env_fields {
        if !valid_name(&f.name) || !env_names.insert(&f.name) || (f.secret && f.default.is_some()) {
            return Err(Error::Validation(
                "Некорректное поле окружения или значение секрета в пакете".into(),
            ));
        }
    }
    Ok(())
}
pub fn validate_value(field: &FormField, value: &Value) -> Result<()> {
    let valid = match field.kind {
        FieldKind::String | FieldKind::File => value.is_string(),
        FieldKind::Number => value.is_number(),
        FieldKind::Boolean => value.is_boolean(),
        FieldKind::Select => value
            .as_str()
            .is_some_and(|s| field.options.iter().any(|o| o == s)),
    };
    if !valid || (field.required && value.as_str().is_some_and(|s| s.trim().is_empty())) {
        return Err(Error::Validation(format!(
            "Проверьте поле «{}»",
            field.label
        )));
    }
    Ok(())
}
pub fn build_argv(fields: &[FormField], values: &BTreeMap<String, Value>) -> Result<Vec<String>> {
    if values
        .keys()
        .any(|key| !fields.iter().any(|f| f.name == *key))
    {
        return Err(Error::Validation("Неизвестный аргумент".into()));
    }
    let mut out = Vec::new();
    for field in fields {
        match values.get(&field.name).or(field.default.as_ref()) {
            Some(value) => {
                validate_value(field, value)?;
                let value = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                out.push(format!("--{}={value}", field.name));
            }
            None if field.required => {
                return Err(Error::Validation(format!(
                    "Заполните поле «{}»",
                    field.label
                )))
            }
            None => {}
        }
    }
    Ok(out)
}
