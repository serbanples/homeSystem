use hs_api_types::v1::{Page, PageQuery, DEFAULT_PAGE_LIMIT, MAX_PAGE_LIMIT};
use serde_json::json;

#[test]
fn limit_is_clamped() {
    let q = |limit| PageQuery {
        cursor: None,
        limit,
    };
    assert_eq!(q(None).effective_limit(), DEFAULT_PAGE_LIMIT);
    assert_eq!(q(Some(0)).effective_limit(), 1);
    assert_eq!(q(Some(10_000)).effective_limit(), MAX_PAGE_LIMIT);
}

#[test]
fn last_page_omits_cursor() {
    let page = Page {
        items: vec![1, 2],
        next_cursor: None,
    };
    assert_eq!(
        serde_json::to_value(page).unwrap(),
        json!({ "items": [1, 2] })
    );
}

#[test]
fn next_cursor_is_camel_case() {
    let page = Page {
        items: Vec::<u8>::new(),
        next_cursor: Some("abc".into()),
    };
    assert_eq!(serde_json::to_value(page).unwrap()["nextCursor"], "abc");
}
