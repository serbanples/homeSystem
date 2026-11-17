//! Typed events between services (e.g. drive → media, drive → thumbnails).
//!
//! - An event is a serde type implementing [`Event`], published on its fixed
//!   `SUBJECT` (`hs.<service>.<noun>.<verb>`) as JSON in an [`Envelope`].
//! - In production the bus is NATS JetStream: every `hs.>` subject is stored in the
//!   `HOMESYSTEM` stream, and each consumer is a named *durable* consumer, so a
//!   service that was down catches up on restart and an event is redelivered until
//!   it is acked.
//! - Without a NATS URL ([`EventsConfig::url`] unset) the bus is in-process: events
//!   reach subscribers in the same process only, with no durability. That is
//!   enough for tests and for a single-service dev run.
//!
//! Publishing never blocks a request on a slow consumer; handlers publish after the
//! change is on disk and only log if publishing fails.

use std::{marker::PhantomData, pin::Pin, time::Duration};

use anyhow::Context;
use futures::{Stream, StreamExt};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::broadcast;
use uuid::Uuid;

pub mod drive;

/// JetStream stream holding every homeSystem event.
pub const STREAM: &str = "HOMESYSTEM";
/// Subjects captured by [`STREAM`].
pub const STREAM_SUBJECTS: &str = "hs.>";
/// How long events are kept in the stream.
pub const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Unacked events are redelivered after this long.
pub const ACK_WAIT: Duration = Duration::from_secs(60);
/// Give up on an event after this many deliveries.
pub const MAX_DELIVER: i64 = 10;

const PUBLISH_TIMEOUT: Duration = Duration::from_secs(5);
const MEMORY_CAPACITY: usize = 1024;

/// A typed event with a fixed subject.
pub trait Event: Serialize + DeserializeOwned + Send + Sync + 'static {
    /// e.g. `hs.drive.file.created`. Must start with `hs.`.
    const SUBJECT: &'static str;
}

/// What goes on the wire: the event plus an id and timestamp.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope<E> {
    /// Unique per publish; JetStream uses it to drop duplicates.
    pub id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub published_at: OffsetDateTime,
    pub event: E,
}

/// `[events]` section of a service config.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventsConfig {
    /// NATS server, e.g. `nats://127.0.0.1:4222`. Unset: in-process bus (dev/tests).
    pub url: Option<String>,
}

/// Handle to the event bus; cheap to clone.
#[derive(Clone)]
pub struct EventBus {
    backend: Backend,
}

#[derive(Clone)]
enum Backend {
    Nats(Box<async_nats::jetstream::Context>),
    Memory(broadcast::Sender<(&'static str, Vec<u8>)>),
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match self.backend {
            Backend::Nats(_) => "nats",
            Backend::Memory(_) => "memory",
        };
        f.debug_struct("EventBus").field("backend", &kind).finish()
    }
}

impl EventBus {
    /// Connect according to `config`: NATS when a URL is set, else in-process.
    pub async fn from_config(config: &EventsConfig) -> anyhow::Result<Self> {
        match &config.url {
            Some(url) => Self::connect(url).await,
            None => {
                tracing::warn!("no events.url configured: events stay inside this process");
                Ok(Self::memory())
            }
        }
    }

    /// In-process bus (no durability, same-process subscribers only).
    pub fn memory() -> Self {
        let (tx, _) = broadcast::channel(MEMORY_CAPACITY);
        Self {
            backend: Backend::Memory(tx),
        }
    }

    /// Connect to NATS and make sure the [`STREAM`] exists.
    pub async fn connect(url: &str) -> anyhow::Result<Self> {
        let client = async_nats::ConnectOptions::new()
            .name("homesystem")
            .connect(url)
            .await
            .with_context(|| format!("connecting to NATS at {url}"))?;
        let js = async_nats::jetstream::new(client);
        js.get_or_create_stream(async_nats::jetstream::stream::Config {
            name: STREAM.to_owned(),
            subjects: vec![STREAM_SUBJECTS.to_owned()],
            max_age: RETENTION,
            storage: async_nats::jetstream::stream::StorageType::File,
            duplicate_window: Duration::from_secs(120),
            ..Default::default()
        })
        .await
        .context("creating the JetStream stream")?;
        tracing::info!(%url, "connected to the event bus");
        Ok(Self {
            backend: Backend::Nats(Box::new(js)),
        })
    }

    /// Publish `event`. With NATS, returns once the server has stored it.
    pub async fn publish<E: Event>(&self, event: E) -> anyhow::Result<()> {
        let envelope = Envelope {
            id: Uuid::now_v7(),
            published_at: OffsetDateTime::now_utc(),
            event,
        };
        let payload = serde_json::to_vec(&envelope)?;
        match &self.backend {
            Backend::Memory(tx) => {
                // No subscribers is fine: nobody is interested yet.
                let _ = tx.send((E::SUBJECT, payload));
            }
            Backend::Nats(js) => {
                let mut headers = async_nats::HeaderMap::new();
                headers.insert("Nats-Msg-Id", envelope.id.to_string().as_str());
                let ack = js
                    .publish_with_headers(E::SUBJECT, headers, payload.into())
                    .await
                    .with_context(|| format!("publishing {}", E::SUBJECT))?;
                tokio::time::timeout(PUBLISH_TIMEOUT, ack)
                    .await
                    .with_context(|| format!("timed out storing {}", E::SUBJECT))?
                    .with_context(|| format!("storing {}", E::SUBJECT))?;
            }
        }
        Ok(())
    }

    /// Publish, logging instead of failing: for handlers whose change is already done.
    pub async fn publish_or_log<E: Event>(&self, event: E) {
        if let Err(e) = self.publish(event).await {
            tracing::warn!(subject = E::SUBJECT, error = %format!("{e:#}"), "event not published");
        }
    }

    /// Receive events of type `E` as the durable consumer `consumer` (e.g.
    /// `"drive-thumbnails"`). Consumers with the same name share the work; with
    /// NATS, events published while the consumer was offline are delivered later.
    pub async fn subscribe<E: Event>(&self, consumer: &str) -> anyhow::Result<Subscription<E>> {
        let inner: Pin<Box<dyn Stream<Item = Raw> + Send>> = match &self.backend {
            Backend::Memory(tx) => {
                let rx = tx.subscribe();
                Box::pin(futures::stream::unfold(rx, |mut rx| async move {
                    loop {
                        match rx.recv().await {
                            Ok((subject, payload)) if subject == E::SUBJECT => {
                                return Some((Raw::memory(payload), rx));
                            }
                            Ok(_) => {}
                            Err(broadcast::error::RecvError::Lagged(n)) => {
                                tracing::warn!(missed = n, "in-process event subscriber lagged");
                            }
                            Err(broadcast::error::RecvError::Closed) => return None,
                        }
                    }
                }))
            }
            Backend::Nats(js) => {
                use async_nats::jetstream::consumer::{pull, AckPolicy, DeliverPolicy};
                let stream = js
                    .get_stream(STREAM)
                    .await
                    .context("opening the event stream")?;
                let consumer = stream
                    .get_or_create_consumer(
                        consumer,
                        pull::Config {
                            durable_name: Some(consumer.to_owned()),
                            filter_subject: E::SUBJECT.to_owned(),
                            ack_policy: AckPolicy::Explicit,
                            ack_wait: ACK_WAIT,
                            max_deliver: MAX_DELIVER,
                            deliver_policy: DeliverPolicy::New,
                            ..Default::default()
                        },
                    )
                    .await
                    .with_context(|| format!("creating consumer {consumer}"))?;
                let messages = consumer.messages().await.context("starting the consumer")?;
                Box::pin(messages.filter_map(|m| async move {
                    match m {
                        Ok(message) => Some(Raw::nats(message)),
                        Err(e) => {
                            tracing::warn!(error = %e, "event stream error");
                            None
                        }
                    }
                }))
            }
        };
        Ok(Subscription {
            inner,
            _event: PhantomData,
        })
    }
}

struct Raw {
    payload: Vec<u8>,
    message: Option<async_nats::jetstream::Message>,
}

impl Raw {
    fn memory(payload: Vec<u8>) -> Self {
        Self {
            payload,
            message: None,
        }
    }

    fn nats(message: async_nats::jetstream::Message) -> Self {
        Self {
            payload: message.payload.to_vec(),
            message: Some(message),
        }
    }
}

/// A stream of typed events for one consumer.
pub struct Subscription<E> {
    inner: Pin<Box<dyn Stream<Item = Raw> + Send>>,
    _event: PhantomData<fn() -> E>,
}

impl<E: Event> Subscription<E> {
    /// The next event; `None` once the bus is gone. Events that don't parse are
    /// logged and dropped (never redelivered).
    pub async fn next(&mut self) -> Option<Delivery<E>> {
        loop {
            let raw = self.inner.next().await?;
            match serde_json::from_slice::<Envelope<E>>(&raw.payload) {
                Ok(envelope) => {
                    return Some(Delivery {
                        envelope,
                        message: raw.message,
                    })
                }
                Err(e) => {
                    tracing::warn!(subject = E::SUBJECT, error = %e, "dropping malformed event");
                    if let Some(message) = raw.message {
                        let _ = message.ack_with(async_nats::jetstream::AckKind::Term).await;
                    }
                }
            }
        }
    }
}

/// One received event. Call [`ack`](Self::ack) once it's handled; an unacked
/// event is redelivered (NATS only) after [`ACK_WAIT`].
pub struct Delivery<E> {
    pub envelope: Envelope<E>,
    message: Option<async_nats::jetstream::Message>,
}

impl<E> Delivery<E> {
    pub fn event(&self) -> &E {
        &self.envelope.event
    }

    pub async fn ack(self) {
        if let Some(message) = self.message {
            if let Err(e) = message.ack().await {
                tracing::warn!(error = %e, "acking event failed");
            }
        }
    }

    /// Ask for redelivery after `delay` (e.g. a transient failure).
    pub async fn retry_later(self, delay: Duration) {
        if let Some(message) = self.message {
            let _ = message
                .ack_with(async_nats::jetstream::AckKind::Nak(Some(delay)))
                .await;
        }
    }
}
