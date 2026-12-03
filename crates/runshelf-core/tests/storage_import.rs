use runshelf_core::*;
use serde_json::json;
use std::{collections::BTreeMap, fs, io::Write, path::Path};

fn legacy(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("index.js"), "console.log('demo');").unwrap();
    fs::write(
        root.join("package.json"),
        r#"{"name":"demo-tool","main":"index.js"}"#,
    )
    .unwrap();
    fs::write(root.join("manifest.json"),r#"{"name":"Демонстрация","args":[{"name":"period","type":"number","label":"Дней","required":true,"default":7},{"name":"verbose","type":"boolean","default":false},{"name":"mode","type":"select","options":["short","full"],"default":"short"}]}"#).unwrap();
    fs::write(
        root.join(".env.example"),
        "# Регион\nREGION=demo\n# Только пример\nAPI_TOKEN=fixture-token-never-copy\n",
    )
    .unwrap();
    fs::write(root.join(".env"), "API_TOKEN=fixture-actual-never-copy").unwrap();
}
#[test]
fn legacy_preview_import_deduplicates_and_preserves_args_contract() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("legacy");
    legacy(&source);
    let lib = Library::new(temp.path().join("new")).unwrap();
    let preview = lib.preview_path(&source).unwrap();
    assert_eq!(preview.name, "Демонстрация");
    assert!(lib.list().unwrap().is_empty());
    let imported = lib.import_path(&source).unwrap();
    assert_eq!(imported.package.runtime, Runtime::Node);
    assert_eq!(
        build_argv(&imported.package.fields, &BTreeMap::new()).unwrap(),
        vec!["--period=7", "--verbose=false", "--mode=short"]
    );
    assert!(!imported.path.join(".env").exists());
    let env = fs::read_to_string(imported.path.join(".env.example")).unwrap();
    assert!(!env.contains("fixture-token"));
    assert!(env.contains("REGION=demo"));
    let secret = imported
        .package
        .env_fields
        .iter()
        .find(|f| f.name == "API_TOKEN")
        .unwrap();
    assert!(secret.secret);
    assert!(secret.default.is_none());
    assert_eq!(
        lib.import_path(&source).unwrap().package.id,
        imported.package.id
    );
    assert_eq!(lib.list().unwrap().len(), 1);
    assert!(fs::read_to_string(source.join(".env.example"))
        .unwrap()
        .contains("fixture-token"));
}
#[test]
fn invalid_entry_and_duplicate_fields_never_commit() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("bad");
    legacy(&source);
    fs::write(source.join("package.json"), r#"{"main":"../outside.js"}"#).unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    assert!(lib.import_path(&source).is_err());
    assert!(lib.list().unwrap().is_empty());
    assert_eq!(
        fs::read_dir(lib.root())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(".import-"))
            .count(),
        0
    );
    fs::write(source.join("package.json"), r#"{"main":"index.js"}"#).unwrap();
    fs::write(
        source.join("manifest.json"),
        r#"{"args":[{"name":"x","type":"string"},{"name":"x","type":"string"}]}"#,
    )
    .unwrap();
    assert!(lib.import_path(&source).is_err());
}
#[test]
fn zip_rejects_traversal_and_accepts_one_top_directory() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    let bad = temp.path().join("bad.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&bad).unwrap());
    zip.start_file("../escape.js", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"bad").unwrap();
    zip.finish().unwrap();
    assert!(lib.import_path(&bad).is_err());
    assert!(!temp.path().join("escape.js").exists());
    let good = temp.path().join("good.zip");
    let mut zip = zip::ZipWriter::new(fs::File::create(&good).unwrap());
    zip.start_file("demo/index.js", zip::write::SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"console.log('ok')").unwrap();
    zip.finish().unwrap();
    assert!(lib
        .import_path(&good)
        .unwrap()
        .path
        .join("index.js")
        .is_file());
}
#[cfg(unix)]
#[test]
fn folder_symlinks_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("legacy");
    legacy(&source);
    std::os::unix::fs::symlink("/etc/hosts", source.join("link")).unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    assert!(lib.import_path(&source).is_err());
}
#[test]
fn settings_never_accept_secret_values_or_arbitrary_secret_references() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("legacy");
    legacy(&source);
    let lib = Library::new(temp.path().join("new")).unwrap();
    let package = lib.import_path(&source).unwrap().package;
    let store = JsonSettingsStore::new(lib.root().into());
    let mut settings = PackageSettings::default();
    settings.values.insert("period".into(), json!(14));
    settings.env_values.insert("REGION".into(), "demo".into());
    settings.secret_refs.insert(
        "API_TOKEN".into(),
        secret_reference(&package.id, "API_TOKEN").unwrap(),
    );
    store.save(&package, &settings).unwrap();
    let before = fs::read(store.path(&package.id).unwrap()).unwrap();
    settings
        .env_values
        .insert("API_TOKEN".into(), "must-not-persist".into());
    assert!(store.save(&package, &settings).is_err());
    assert_eq!(fs::read(store.path(&package.id).unwrap()).unwrap(), before);
    settings.env_values.remove("API_TOKEN");
    settings
        .secret_refs
        .insert("API_TOKEN".into(), "must-not-persist".into());
    assert!(store.save(&package, &settings).is_err());
    assert_eq!(store.load(&package).unwrap().values["period"], json!(14));
    assert_eq!(
        format!("{:?}", SecretValue::new("demo-secret".into())),
        "SecretValue([REDACTED])"
    );
}
#[test]
fn migration_is_read_only_idempotent_and_preserves_groups() {
    let temp = tempfile::tempdir().unwrap();
    let old = temp.path().join("old");
    legacy(&old.join("demo-id/current"));
    let index = r#"{"version":1,"scripts":[{"id":"demo-id","name":"Моя сводка","group":"Демо","tags":["пример"]}]}"#;
    fs::write(old.join("library.json"), index).unwrap();
    let original = fs::read(old.join("demo-id/current/.env")).unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    let report = lib.migrate_legacy(&old).unwrap();
    assert_eq!(report.imported, 1);
    assert!(report.errors.is_empty());
    let entry = lib.entries().unwrap().remove(0);
    assert_eq!(entry.package.name, "Моя сводка");
    assert_eq!(entry.group.as_deref(), Some("Демо"));
    assert_eq!(entry.tags, vec!["пример"]);
    let report = lib.migrate_legacy(&old).unwrap();
    assert_eq!(report.imported, 0);
    assert_eq!(report.skipped, 1);
    assert_eq!(fs::read_to_string(old.join("library.json")).unwrap(), index);
    assert_eq!(
        fs::read(old.join("demo-id/current/.env")).unwrap(),
        original
    );
    assert!(lib.migrate_legacy(lib.root()).is_err());
}
#[test]
fn library_lock_releases_after_drop() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("new");
    let lib = Library::new(root.clone()).unwrap();
    assert!(Library::new(root.clone()).is_err());
    drop(lib);
    assert!(Library::new(root).is_ok());
}

#[test]
fn importing_the_library_itself_is_rejected_without_recursive_staging() {
    let temp = tempfile::tempdir().unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    assert!(lib.preview_path(temp.path()).is_err());
    assert!(lib.import_path(lib.root()).is_err());
    assert!(lib.list().unwrap().is_empty());
}

#[test]
fn oversized_package_is_refused_before_copying_its_payload() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("large");
    fs::create_dir(&source).unwrap();
    let file = fs::File::create(source.join("index.js")).unwrap();
    file.set_len(129 * 1024 * 1024).unwrap();
    let lib = Library::new(temp.path().join("new")).unwrap();
    let error = lib.import_path(&source).unwrap_err().to_string();
    assert!(error.contains("128 MiB"));
    assert!(lib.list().unwrap().is_empty());
    assert_eq!(
        fs::read_dir(lib.root().join("packages")).unwrap().count(),
        0
    );
}
#[test]
fn unknown_versions_and_argument_types_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("legacy");
    legacy(&source);
    let lib = Library::new(temp.path().join("new")).unwrap();
    let package = lib.import_path(&source).unwrap().package;
    let mut values = BTreeMap::new();
    values.insert("period".into(), json!("$(echo never-shell)"));
    assert!(build_argv(&package.fields, &values).is_err());
    let store = JsonSettingsStore::new(lib.root().into());
    let settings = PackageSettings {
        schema_version: 99,
        ..PackageSettings::default()
    };
    assert!(store.save(&package, &settings).is_err());
}
