//! The homeSystem public API contract.
//!
//! Everything that crosses the network (clients ↔ gateway, apps ↔ gateway) is defined
//! here so it has a single source of truth and an OpenAPI schema (via `utoipa`).
//!
//! Conventions for all wire types:
//! - JSON field names are `camelCase` (`#[serde(rename_all = "camelCase")]`).
//! - Optional fields are omitted when absent, never sent as `null`.
//! - Breaking changes go in a new module (`v2`) served side by side with `v1`.
//!
//! Services contribute their paths as separate `utoipa` documents which are merged
//! into [`v1::openapi()`] by `cargo xtask openapi`.

pub mod v1;
