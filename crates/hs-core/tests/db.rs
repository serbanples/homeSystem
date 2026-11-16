use hs_core::db::{open_sqlite, open_sqlite_memory};

#[tokio::test]
async fn file_database_uses_wal_and_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nested/dir/svc.db");
    let pool = open_sqlite(&path).await.unwrap();
    assert!(path.exists(), "database file and parent dirs are created");

    let (mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(mode, "wal");
    let (fk,): (i64,) = sqlx::query_as("PRAGMA foreign_keys")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(fk, 1);
}

#[tokio::test]
async fn foreign_keys_are_enforced() {
    let pool = open_sqlite_memory().await.unwrap();
    sqlx::query("CREATE TABLE parent (id INTEGER PRIMARY KEY)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("CREATE TABLE child (parent_id INTEGER NOT NULL REFERENCES parent(id))")
        .execute(&pool)
        .await
        .unwrap();
    let orphan = sqlx::query("INSERT INTO child (parent_id) VALUES (42)")
        .execute(&pool)
        .await;
    assert!(orphan.is_err());
}

#[tokio::test]
async fn memory_database_persists_across_queries() {
    let pool = open_sqlite_memory().await.unwrap();
    sqlx::query("CREATE TABLE t (v TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO t VALUES ('x')")
        .execute(&pool)
        .await
        .unwrap();
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM t")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1);
}
