use std::time::Duration;

use hs_api_types::v1::Space;
use hs_core::{
    events::{
        drive::{EntryDeleted, FileCreated},
        EventBus, EventsConfig,
    },
    testing::NatsServer,
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);

fn created(path: &str) -> FileCreated {
    FileCreated {
        space: Space::Home,
        owner: Some(Uuid::nil()),
        path: path.to_owned(),
        size: 3,
        mime_type: "text/plain".to_owned(),
        actor: Uuid::nil(),
    }
}

async fn next<E: hs_core::events::Event>(
    sub: &mut hs_core::events::Subscription<E>,
) -> hs_core::events::Delivery<E> {
    tokio::time::timeout(WAIT, sub.next())
        .await
        .expect("timed out waiting for an event")
        .expect("subscription ended")
}

#[tokio::test]
async fn memory_bus_delivers_typed_events_by_subject() {
    let bus = EventBus::from_config(&EventsConfig::default())
        .await
        .unwrap();
    let mut files = bus.subscribe::<FileCreated>("test").await.unwrap();
    let mut deletes = bus.subscribe::<EntryDeleted>("test").await.unwrap();

    bus.publish(created("/a.txt")).await.unwrap();
    bus.publish(EntryDeleted {
        space: Space::Shared,
        owner: None,
        path: "/old".into(),
        actor: Uuid::nil(),
    })
    .await
    .unwrap();

    let got = next(&mut files).await;
    assert_eq!(got.event(), &created("/a.txt"));
    got.ack().await;
    assert_eq!(next(&mut deletes).await.event().path, "/old");
}

#[tokio::test]
async fn publishing_without_subscribers_is_fine() {
    EventBus::memory().publish(created("/x")).await.unwrap();
}

#[tokio::test]
async fn nats_round_trip_and_durable_catch_up() {
    let Some(nats) = NatsServer::start() else {
        return;
    };
    let bus = EventBus::connect(&nats.url).await.unwrap();

    let mut sub = bus.subscribe::<FileCreated>("thumbs").await.unwrap();
    bus.publish(created("/one")).await.unwrap();
    let got = next(&mut sub).await;
    assert_eq!(got.event().path, "/one");
    got.ack().await;

    // The consumer goes away; events published meanwhile wait for it.
    drop(sub);
    bus.publish(created("/two")).await.unwrap();
    bus.publish(created("/three")).await.unwrap();

    // A second service instance (new connection) resumes the same durable consumer.
    let bus2 = EventBus::connect(&nats.url).await.unwrap();
    let mut sub = bus2.subscribe::<FileCreated>("thumbs").await.unwrap();
    let mut paths = Vec::new();
    for _ in 0..2 {
        let got = next(&mut sub).await;
        paths.push(got.event().path.clone());
        got.ack().await;
    }
    assert_eq!(paths, ["/two", "/three"]);
}

#[tokio::test]
async fn nats_unacked_events_are_redelivered() {
    let Some(nats) = NatsServer::start() else {
        return;
    };
    let bus = EventBus::connect(&nats.url).await.unwrap();
    let mut sub = bus.subscribe::<FileCreated>("retry").await.unwrap();
    bus.publish(created("/flaky")).await.unwrap();

    let first = next(&mut sub).await;
    first.retry_later(Duration::from_millis(50)).await;
    let again = next(&mut sub).await;
    assert_eq!(again.event().path, "/flaky");
    again.ack().await;
}
