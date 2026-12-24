//! Databases as earlier versions of Devpulse left them.
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::path::Path;

/// A database with only the migrations that come before `version`.
pub async fn database_before(version: &str, dir: &Path, path: &Path) -> SqlitePool {
    let old = dir.join("migrations");
    std::fs::create_dir(&old).unwrap();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name().to_string_lossy().as_ref() < version {
            std::fs::copy(entry.path(), old.join(entry.file_name())).unwrap();
        }
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .foreign_keys(true);
    let pool = SqlitePool::connect_with(options).await.unwrap();
    sqlx::migrate::Migrator::new(old.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    pool
}
