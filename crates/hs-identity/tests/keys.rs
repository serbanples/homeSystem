use std::time::Duration;

use hs_api_types::v1::Role;
use hs_core::auth::{Claims, TokenIssuer, TokenVerifier};
use hs_identity::{keys, Config};
use uuid::Uuid;

#[test]
fn key_is_created_once_and_reused() {
    let dir = tempfile::tempdir().unwrap();
    let first = keys::load_or_create(dir.path()).unwrap();
    let second = keys::load_or_create(dir.path()).unwrap();
    assert_eq!(first.kid(), second.kid());
    assert_eq!(first.seed(), second.seed());

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("signing-key.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "private key must be owner-only");
    }
}

#[test]
fn published_keys_verify_issued_tokens() {
    let dir = tempfile::tempdir().unwrap();
    let key = keys::load_or_create(dir.path()).unwrap();
    let public = dir.path().join("pub/public.json");
    keys::publish(&key, &public).unwrap();

    let claims = Claims::new(
        Uuid::now_v7(),
        Uuid::now_v7(),
        Role::Admin,
        Duration::from_secs(60),
    );
    let token = TokenIssuer::new(&key).sign(&claims).unwrap();
    let verified = TokenVerifier::from_file(&public)
        .unwrap()
        .verify(&token)
        .unwrap();
    assert_eq!(verified, claims);
}

#[tokio::test]
async fn init_creates_db_key_and_public_file() {
    let dir = tempfile::tempdir().unwrap();
    let config = Config {
        data_dir: dir.path().join("identity"),
        public_keys_path: dir.path().join("keys/public.json"),
        ..Config::default()
    };
    let state = hs_identity::init(&config).await.unwrap();
    assert!(config.db_path().exists());
    assert!(config.public_keys_path.exists());
    assert_eq!(hs_identity::store::count_users(&state.db).await.unwrap(), 0);
}
