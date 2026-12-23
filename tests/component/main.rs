//! The built component on the real broker host, against a real HTTP server on this machine.
#![allow(clippy::expect_used, clippy::panic)]

mod broker;
mod cedar;
mod commands;
mod public_service;
mod server;

use dekopon_mcp_provider::McpProvider;
use dekopon_provider_sdk_testkit::{ConformanceError, conformance};

#[test]
fn the_built_component_conforms() -> Result<(), ConformanceError> {
    conformance::<McpProvider>(broker::component())
}
