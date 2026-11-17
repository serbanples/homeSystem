mod common;

use axum::http::StatusCode;
use common::gateway;

#[tokio::test]
async fn serves_web_client_with_spa_fallback() {
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<html>app</html>").unwrap();
    std::fs::create_dir(web.path().join("assets")).unwrap();
    std::fs::write(web.path().join("assets/app.js"), "console.log(1)").unwrap();
    let gw = gateway(vec![], Some(web.path().to_path_buf()));

    let res = gw.get("/", None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes, b"<html>app</html>");

    let res = gw.get("/assets/app.js", None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes, b"console.log(1)");

    // Client-side routes get index.html.
    let res = gw.get("/drive/home/Photos", None).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.bytes, b"<html>app</html>");

    // …but API paths never do.
    let res = gw.get("/api/v1/unknown", None).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(res.json()["code"], "not_found");
}

#[tokio::test]
async fn no_web_root_means_404() {
    let gw = gateway(vec![], None);
    assert_eq!(gw.get("/", None).await.status, StatusCode::NOT_FOUND);
}
