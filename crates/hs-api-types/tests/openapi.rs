use hs_api_types::v1::{openapi, BASE_PATH, BEARER_SCHEME};

#[test]
fn base_doc_has_security_scheme_and_shared_schemas() {
    let doc = openapi();
    let components = doc.components.expect("components present");
    assert!(components.security_schemes.contains_key(BEARER_SCHEME));
    assert!(components.schemas.contains_key("ApiError"));
    assert!(components.schemas.contains_key("ErrorCode"));
    assert_eq!(doc.servers.expect("servers")[0].url, BASE_PATH);
}
