use std::time::Duration;

use hs_api_types::v1::Role;
use hs_core::auth::{Claims, PublicKeySet, SigningKeyPair, TokenError, TokenIssuer, TokenVerifier};
use uuid::Uuid;

fn claims(ttl: Duration) -> Claims {
    Claims::new(Uuid::now_v7(), Uuid::now_v7(), Role::Member, ttl)
}

fn verifier_for(keys: &[&SigningKeyPair]) -> TokenVerifier {
    TokenVerifier::new(&PublicKeySet {
        keys: keys.iter().map(|k| k.public_key()).collect(),
    })
    .unwrap()
}

#[test]
fn issued_token_verifies_and_round_trips_claims() {
    let key = SigningKeyPair::generate();
    let claims = claims(Duration::from_secs(300));
    let token = TokenIssuer::new(&key).sign(&claims).unwrap();
    assert_eq!(verifier_for(&[&key]).verify(&token).unwrap(), claims);
}

#[test]
fn expired_token_is_rejected() {
    let key = SigningKeyPair::generate();
    let mut claims = claims(Duration::ZERO);
    claims.iat -= 3600;
    claims.exp -= 3600;
    let token = TokenIssuer::new(&key).sign(&claims).unwrap();
    assert!(matches!(
        verifier_for(&[&key]).verify(&token),
        Err(TokenError::Expired)
    ));
}

#[test]
fn token_from_unknown_key_is_rejected() {
    let trusted = SigningKeyPair::generate();
    let attacker = SigningKeyPair::generate();
    let token = TokenIssuer::new(&attacker)
        .sign(&claims(Duration::from_secs(60)))
        .unwrap();
    assert!(matches!(
        verifier_for(&[&trusted]).verify(&token),
        Err(TokenError::UnknownKey)
    ));
}

#[test]
fn forged_signature_with_known_kid_is_rejected() {
    let trusted = SigningKeyPair::generate();
    // Attacker reuses the trusted kid but signs with their own key.
    let attacker = SigningKeyPair::from_seed(trusted.kid(), [7u8; 32]);
    let token = TokenIssuer::new(&attacker)
        .sign(&claims(Duration::from_secs(60)))
        .unwrap();
    assert!(matches!(
        verifier_for(&[&trusted]).verify(&token),
        Err(TokenError::Invalid(_))
    ));
}

#[test]
fn tampered_payload_is_rejected() {
    let key = SigningKeyPair::generate();
    let token = TokenIssuer::new(&key)
        .sign(&claims(Duration::from_secs(60)))
        .unwrap();
    let mut parts: Vec<String> = token.split('.').map(str::to_owned).collect();
    let mut admin = claims(Duration::from_secs(60));
    admin.role = Role::Admin;
    use base64::Engine;
    parts[1] = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(&admin).unwrap());
    assert!(verifier_for(&[&key]).verify(&parts.join(".")).is_err());
}

#[test]
fn wrong_audience_is_rejected() {
    let key = SigningKeyPair::generate();
    let mut claims = claims(Duration::from_secs(60));
    claims.aud = "someone-else".into();
    let token = TokenIssuer::new(&key).sign(&claims).unwrap();
    assert!(verifier_for(&[&key]).verify(&token).is_err());
}

#[test]
fn garbage_is_malformed() {
    let key = SigningKeyPair::generate();
    assert!(matches!(
        verifier_for(&[&key]).verify("not-a-jwt"),
        Err(TokenError::Malformed)
    ));
}

#[test]
fn rotation_accepts_old_and_new_keys() {
    let old = SigningKeyPair::generate();
    let new = SigningKeyPair::generate();
    let verifier = verifier_for(&[&old, &new]);
    for key in [&old, &new] {
        let token = TokenIssuer::new(key)
            .sign(&claims(Duration::from_secs(60)))
            .unwrap();
        assert!(verifier.verify(&token).is_ok());
    }
}

#[test]
fn key_set_file_round_trips() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys/public.json");
    let key = SigningKeyPair::generate();
    let set = PublicKeySet {
        keys: vec![key.public_key()],
    };
    set.save(&path).unwrap();
    assert_eq!(PublicKeySet::load(&path).unwrap(), set);

    let token = TokenIssuer::new(&key)
        .sign(&claims(Duration::from_secs(60)))
        .unwrap();
    assert!(TokenVerifier::from_file(&path)
        .unwrap()
        .verify(&token)
        .is_ok());
}

#[test]
fn empty_key_set_is_an_error() {
    assert!(TokenVerifier::new(&PublicKeySet::default()).is_err());
}

#[test]
fn signing_key_debug_does_not_leak_seed() {
    let key = SigningKeyPair::from_seed("k1", [42u8; 32]);
    let debug = format!("{key:?}");
    assert!(debug.contains("k1"));
    assert!(!debug.contains("42"));
}
