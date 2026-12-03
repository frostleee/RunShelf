use crate::{
    atomic_json, safe_relative, validate_package, DependencySpec, EnvField, Error, FieldKind,
    FormField, ImportedPackage, Result, Runtime, ToolPackage, SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 10_000;
const MAX_DEPTH: usize = 32;
const PACKAGE_FILE: &str = "runshelf.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub package: ToolPackage,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}
#[derive(Debug, Serialize, Deserialize)]
struct LibraryIndex {
    schema_version: u32,
    packages: Vec<LibraryEntry>,
}
impl Default for LibraryIndex {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            packages: Vec::new(),
        }
    }
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct MigrationReport {
    pub imported: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Library {
    root: PathBuf,
    _lock: Arc<fs::File>,
    operations: Arc<Mutex<()>>,
}
impl Library {
    pub fn new(root: PathBuf) -> Result<Self> {
        fs::create_dir_all(root.join("packages"))?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".runshelf.lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|_| {
            Error::Validation("Библиотека уже открыта другим экземпляром RunShelf".into())
        })?;
        Ok(Self {
            root,
            _lock: Arc::new(lock),
            operations: Arc::new(Mutex::new(())),
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn package_path(&self, id: &str) -> PathBuf {
        self.root.join("packages").join(id).join("source")
    }
    fn index_path(&self) -> PathBuf {
        self.root.join("library.json")
    }
    fn index(&self) -> Result<LibraryIndex> {
        match fs::read(self.index_path()) {
            Ok(data) => {
                let index: LibraryIndex = serde_json::from_slice(&data)?;
                if index.schema_version != SCHEMA_VERSION {
                    return Err(Error::Validation(
                        "Неподдерживаемая версия библиотеки".into(),
                    ));
                }
                Ok(index)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LibraryIndex::default()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn entries(&self) -> Result<Vec<LibraryEntry>> {
        Ok(self.index()?.packages)
    }
    pub fn list(&self) -> Result<Vec<ImportedPackage>> {
        self.index()?
            .packages
            .into_iter()
            .map(|entry| {
                crate::settings::validate_id(&entry.package.id)?;
                Ok(ImportedPackage {
                    path: self.package_path(&entry.package.id),
                    package: entry.package,
                })
            })
            .collect()
    }
    fn stage(&self, source: &Path) -> Result<(tempfile::TempDir, PathBuf, ToolPackage)> {
        let actual_source = source.canonicalize()?;
        let actual_library = self.root.canonicalize()?;
        if actual_source.is_dir()
            && (actual_library.starts_with(&actual_source)
                || actual_source.starts_with(&actual_library))
        {
            return Err(Error::Validation(
                "Импортируйте исходный пакет из каталога вне библиотеки RunShelf".into(),
            ));
        }
        if fs::symlink_metadata(source)?.file_type().is_symlink() {
            return Err(Error::Validation(
                "Ссылки при импорте не поддерживаются".into(),
            ));
        }
        let stage = tempfile::Builder::new()
            .prefix(".import-")
            .tempdir_in(&self.root)?;
        let dest = stage.path().join("source");
        fs::create_dir(&dest)?;
        let mut budget = Budget::default();
        if source.is_dir() {
            copy_tree(source, &dest, &mut budget, 0)?;
        } else if source
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            extract_zip(source, &dest, &mut budget)?;
        } else {
            let filename = source
                .file_name()
                .ok_or_else(|| Error::Validation("Нет имени файла".into()))?;
            budget.add(fs::metadata(source)?.len())?;
            fs::copy(source, dest.join(filename))?;
        }
        let dest = flatten(&dest)?;
        let mut package = inspect_package(&dest)?;
        validate_package(&package, &dest)?;
        scrub_example(&dest, &package)?;
        package.id = hash_tree(&dest)?;
        Ok((stage, dest, package))
    }
    pub fn preview_path(&self, source: &Path) -> Result<ToolPackage> {
        let (_stage, _path, package) = self.stage(source)?;
        Ok(package)
    }
    pub fn import_path(&self, source: &Path) -> Result<ImportedPackage> {
        let _operation = self.operations.lock().map_err(|_| {
            Error::Validation("Предыдущая операция библиотеки завершилась аварийно".into())
        })?;
        let (_stage, staged, package) = self.stage(source)?;
        let mut index = self.index()?;
        let final_dir = self.root.join("packages").join(&package.id);
        if index.packages.iter().any(|e| e.package.id == package.id) {
            return Ok(ImportedPackage {
                path: final_dir.join("source"),
                package,
            });
        }
        // The metadata and source commit together as one directory rename.
        let commit = tempfile::Builder::new()
            .prefix(".commit-")
            .tempdir_in(self.root.join("packages"))?;
        fs::rename(staged, commit.path().join("source"))?;
        atomic_json(&commit.path().join("package.json"), &package)?;
        if final_dir.exists() {
            // Recover an interrupted index write only if its source really matches.
            let previous: ToolPackage =
                serde_json::from_slice(&fs::read(final_dir.join("package.json"))?)?;
            if previous.id != package.id || hash_tree(&final_dir.join("source"))? != package.id {
                return Err(Error::Validation(
                    "Каталог пакета уже существует и не прошёл проверку".into(),
                ));
            }
        } else {
            fs::rename(commit.path(), &final_dir)?;
        }
        index.packages.push(LibraryEntry {
            package: package.clone(),
            group: None,
            tags: Vec::new(),
        });
        atomic_json(&self.index_path(), &index)?;
        Ok(ImportedPackage {
            path: final_dir.join("source"),
            package,
        })
    }
    pub fn migrate_legacy(&self, source: &Path) -> Result<MigrationReport> {
        let source = source.canonicalize()?;
        let target = self.root.canonicalize()?;
        if source == target || target.starts_with(&source) || source.starts_with(&target) {
            return Err(Error::Validation(
                "Новая и старая библиотеки должны находиться отдельно".into(),
            ));
        }
        let raw: Value = serde_json::from_slice(&fs::read(source.join("library.json"))?)?;
        if raw.get("version").and_then(Value::as_u64) != Some(1) {
            return Err(Error::Validation(
                "Неподдерживаемая версия библиотеки Scripter".into(),
            ));
        }
        let scripts = raw
            .get("scripts")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Validation("Не найдена библиотека Scripter".into()))?;
        let mut report = MigrationReport::default();
        for script in scripts {
            let id = script.get("id").and_then(Value::as_str).unwrap_or("");
            if crate::settings::validate_id(id).is_err() {
                report
                    .errors
                    .push("Пропущена запись с некорректным ID".into());
                continue;
            }
            let old = source.join(id).join("current");
            // Reject symlinked ancestors before touching the old package.
            let safe = old.canonicalize().is_ok_and(|p| p.starts_with(&source))
                && !fs::symlink_metadata(source.join(id))
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(true);
            if !safe {
                report.errors.push(format!("{id}: недопустимый путь"));
                continue;
            }
            let before = self.index()?.packages.len();
            match self.import_path(&old) {
                Ok(imported) => {
                    let _operation = self.operations.lock().map_err(|_| {
                        Error::Validation(
                            "Предыдущая операция библиотеки завершилась аварийно".into(),
                        )
                    })?;
                    let mut index = self.index()?;
                    if let Some(entry) = index
                        .packages
                        .iter_mut()
                        .find(|e| e.package.id == imported.package.id)
                    {
                        if let Some(name) = script
                            .get("name")
                            .and_then(Value::as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            entry.package.name = name.to_owned();
                        }
                        entry.group = script
                            .get("group")
                            .and_then(Value::as_str)
                            .map(str::to_owned);
                        entry.tags = script
                            .get("tags")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default();
                    }
                    if index.packages.len() > before {
                        report.imported += 1;
                    } else {
                        report.skipped += 1;
                    }
                    atomic_json(&self.index_path(), &index)?;
                }
                Err(_) => report
                    .errors
                    .push(format!("{id}: пакет не прошёл проверку импорта")),
            }
        }
        Ok(report)
    }
}

#[derive(Default)]
struct Budget {
    files: usize,
    bytes: u64,
}
impl Budget {
    fn add(&mut self, bytes: u64) -> Result<()> {
        self.files += 1;
        self.bytes = self
            .bytes
            .checked_add(bytes)
            .ok_or_else(|| Error::Validation("Слишком большой пакет".into()))?;
        if self.files > MAX_FILES || self.bytes > MAX_BYTES {
            return Err(Error::Validation(
                "Пакет превышает лимит 128 MiB / 10000 файлов".into(),
            ));
        }
        Ok(())
    }
}
fn excluded(name: &str) -> bool {
    matches!(
        name,
        "node_modules"
            | ".git"
            | ".venv"
            | "venv"
            | "__pycache__"
            | ".DS_Store"
            | "__MACOSX"
            | "params.json"
            | "settings.json"
    ) || (name.starts_with(".env") && name != ".env.example")
}
fn copy_tree(source: &Path, dest: &Path, budget: &mut Budget, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Err(Error::Validation("Слишком глубокий каталог".into()));
    }
    let mut entries = fs::read_dir(source)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name();
        if excluded(&name.to_string_lossy()) {
            continue;
        }
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            return Err(Error::Validation(
                "Пакет содержит символическую ссылку".into(),
            ));
        }
        if ty.is_dir() {
            budget.add(0)?;
            fs::create_dir(dest.join(&name))?;
            copy_tree(&entry.path(), &dest.join(&name), budget, depth + 1)?;
        } else if ty.is_file() {
            budget.add(entry.metadata()?.len())?;
            fs::copy(entry.path(), dest.join(name))?;
        } else {
            return Err(Error::Validation("Пакет содержит специальный файл".into()));
        }
    }
    Ok(())
}
fn extract_zip(source: &Path, dest: &Path, budget: &mut Budget) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(source)?)?;
    if archive.len() > MAX_FILES {
        return Err(Error::Validation("Слишком много элементов в ZIP".into()));
    }
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let path = Path::new(file.name().trim_end_matches('/'));
        if !safe_relative(path) || path.components().count() > MAX_DEPTH {
            return Err(Error::Validation("Небезопасный путь в ZIP".into()));
        }
        if file
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(Error::Validation(
                "ZIP содержит символическую ссылку".into(),
            ));
        }
        if path
            .components()
            .any(|c| excluded(&c.as_os_str().to_string_lossy()))
        {
            continue;
        }
        let target = dest.join(path);
        budget.add(file.size())?;
        if file.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(target)?;
        let size = file.size();
        let copied = std::io::copy(&mut (&mut file).take(size + 1), &mut out)?;
        if copied != size {
            return Err(Error::Validation(
                "Размер файла ZIP не соответствует заявленному".into(),
            ));
        }
        out.flush()?;
    }
    Ok(())
}
fn flatten(root: &Path) -> Result<PathBuf> {
    let entries = fs::read_dir(root)?.collect::<std::io::Result<Vec<_>>>()?;
    if entries.len() == 1 && entries[0].file_type()?.is_dir() {
        Ok(entries[0].path())
    } else {
        Ok(root.to_path_buf())
    }
}
fn inspect_package(root: &Path) -> Result<ToolPackage> {
    if root.join(PACKAGE_FILE).is_file() {
        return Ok(serde_json::from_slice(&fs::read(root.join(PACKAGE_FILE))?)?);
    }
    let manifest: Value = if root.join("manifest.json").exists() {
        serde_json::from_slice(&fs::read(root.join("manifest.json"))?)?
    } else {
        Value::Null
    };
    let node: Value = if root.join("package.json").exists() {
        serde_json::from_slice(&fs::read(root.join("package.json"))?)?
    } else {
        Value::Null
    };
    let only_python =
        !root.join("index.js").exists() && node.is_null() && root.join("main.py").is_file();
    let runtime = if only_python {
        Runtime::Python
    } else {
        Runtime::Node
    };
    let entry = if only_python {
        PathBuf::from("main.py")
    } else {
        PathBuf::from(
            node.get("main")
                .and_then(Value::as_str)
                .unwrap_or("index.js"),
        )
    };
    let mut fields = Vec::new();
    if let Some(args) = manifest.get("args").and_then(Value::as_array) {
        for arg in args {
            let name = arg
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| Error::Validation("У legacy-поля нет имени".into()))?
                .to_owned();
            let kind = match arg.get("type").and_then(Value::as_str) {
                Some("string") => FieldKind::String,
                Some("number") => FieldKind::Number,
                Some("boolean") => FieldKind::Boolean,
                Some("select") => FieldKind::Select,
                Some("file") => FieldKind::File,
                _ => return Err(Error::Validation("Неизвестный тип legacy-поля".into())),
            };
            fields.push(FormField {
                label: arg
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or(&name)
                    .to_owned(),
                name,
                description: arg
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
                kind,
                required: arg
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                default: arg.get("default").cloned(),
                options: arg
                    .get("options")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
    }
    let env_fields = match fs::read_to_string(root.join(".env.example")) {
        Ok(s) => parse_env_example(&s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    Ok(ToolPackage {
        schema_version: SCHEMA_VERSION,
        id: String::new(),
        name: manifest
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| node.get("name").and_then(Value::as_str))
            .unwrap_or("Импортированный инструмент")
            .into(),
        description: manifest
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .into(),
        runtime,
        entry,
        fields,
        env_fields,
        dependencies: DependencySpec {
            npm: !node.is_null(),
            requirements: root
                .join("requirements.txt")
                .is_file()
                .then(|| PathBuf::from("requirements.txt")),
        },
    })
}
pub fn parse_env_example(text: &str) -> Vec<EnvField> {
    let mut comments = Vec::new();
    let mut fields = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            comments.clear();
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            comments.push(comment.trim().to_owned());
            continue;
        }
        if let Some((name, value)) = line.strip_prefix("export ").unwrap_or(line).split_once('=') {
            let name = name.trim();
            if !crate::valid_name(name) {
                comments.clear();
                continue;
            }
            let upper = name.to_ascii_uppercase();
            let secret = [
                "TOKEN",
                "SECRET",
                "PASSWORD",
                "API_KEY",
                "PRIVATE_KEY",
                "CREDENTIAL",
            ]
            .iter()
            .any(|s| upper.contains(s));
            let value = value.trim();
            let value = if value.len() >= 2
                && ((value.starts_with('"') && value.ends_with('"'))
                    || (value.starts_with('\'') && value.ends_with('\'')))
            {
                &value[1..value.len() - 1]
            } else {
                value
            };
            fields.push(EnvField {
                name: name.into(),
                label: name.into(),
                description: comments.join(" "),
                secret,
                default: (!secret).then(|| value.to_owned()),
            });
        }
        comments.clear();
    }
    fields
}
fn scrub_example(root: &Path, package: &ToolPackage) -> Result<()> {
    let path = root.join(".env.example");
    if !path.exists() {
        return Ok(());
    }
    let mut text = String::new();
    for field in &package.env_fields {
        if !field.description.is_empty() {
            text.push_str("# ");
            text.push_str(&field.description.replace('\n', " "));
            text.push('\n');
        }
        text.push_str(&field.name);
        text.push('=');
        if !field.secret {
            text.push_str(field.default.as_deref().unwrap_or(""));
        }
        text.push('\n');
    }
    fs::write(path, text)?;
    Ok(())
}
fn hash_tree(root: &Path) -> Result<String> {
    fn walk(root: &Path, path: &Path, hasher: &mut Sha256) -> Result<()> {
        let mut entries = fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            if entry.file_type()?.is_symlink() {
                return Err(Error::Validation("Ссылка в сохранённом пакете".into()));
            }
            if entry.file_type()?.is_dir() {
                walk(root, &entry.path(), hasher)?;
            } else {
                let path = entry.path();
                let relative = path
                    .strip_prefix(root)
                    .map_err(|_| Error::Validation("Некорректный путь".into()))?
                    .to_string_lossy()
                    .replace('\\', "/");
                hasher.update((relative.len() as u64).to_le_bytes());
                hasher.update(relative.as_bytes());
                hasher.update(entry.metadata()?.len().to_le_bytes());
                let mut file = fs::File::open(path)?;
                let mut buf = [0u8; 8192];
                loop {
                    let count = file.read(&mut buf)?;
                    if count == 0 {
                        break;
                    }
                    hasher.update(&buf[..count]);
                }
            }
        }
        Ok(())
    }
    let mut hasher = Sha256::new();
    walk(root, root, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}
