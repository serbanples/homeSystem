mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{app, app_with_events, TestApp};
use hs_api_types::v1::{Role, Space};
use hs_core::{
    events::{
        drive::{EntryDeleted, EntryMoved, FileCreated},
        Event, EventBus, Subscription,
    },
    testing::NatsServer,
};
use serde_json::json;

async fn next<E: Event + Clone>(sub: &mut Subscription<E>) -> E {
    let delivery = tokio::time::timeout(Duration::from_secs(10), sub.next())
        .await
        .expect("timed out waiting for an event")
        .expect("subscription ended");
    let event = delivery.event().clone();
    delivery.ack().await;
    event
}

async fn upload_emits_file_created(app: TestApp) {
    let mut sub = app
        .events
        .subscribe::<FileCreated>("test-consumer")
        .await
        .unwrap();
    let ana = app.user(Role::Member);
    let res = app.upload(&ana, "home", "/notes.txt", b"hello").await;
    assert_eq!(res.status, StatusCode::CREATED);

    let event = next(&mut sub).await;
    assert_eq!(
        event,
        FileCreated {
            space: Space::Home,
            owner: Some(ana.id),
            path: "/notes.txt".into(),
            size: 5,
            mime_type: "text/plain".into(),
            actor: ana.id,
        }
    );
}

#[tokio::test]
async fn upload_publishes_file_created_in_process() {
    upload_emits_file_created(app().await).await;
}

#[tokio::test]
async fn upload_publishes_file_created_over_nats() {
    let Some(nats) = NatsServer::start() else {
        return;
    };
    let bus = EventBus::connect(&nats.url).await.unwrap();
    upload_emits_file_created(app_with_events(bus).await).await;
}

#[tokio::test]
async fn move_and_delete_publish_events() {
    let app = app().await;
    let mut moves = app.events.subscribe::<EntryMoved>("t").await.unwrap();
    let mut deletes = app.events.subscribe::<EntryDeleted>("t").await.unwrap();
    let bob = app.user(Role::Member);
    app.upload(&bob, "shared", "/a.txt", b"x").await;

    let res = app
        .json(
            &bob,
            Method::POST,
            "/shared/move",
            json!({ "from": "/a.txt", "to": "/b.txt" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let moved = next(&mut moves).await;
    assert_eq!(
        (moved.from.as_str(), moved.to.as_str()),
        ("/a.txt", "/b.txt")
    );
    assert_eq!(moved.owner, None);

    let res = app
        .send(
            Some(&bob),
            Method::DELETE,
            "/shared/entry?path=/b.txt",
            &[],
            axum::body::Body::empty(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(next(&mut deletes).await.path, "/b.txt");
}
