//! Shared local control contract used by Riffra Hosts and CLI clients.
//!
//! This crate owns only protocol, endpoint, framing, and local transport
//! concerns. It deliberately has no dependency on the production Core or on
//! any Host runtime implementation.

mod client;
mod endpoint;
mod local_files;
mod process;
mod protocol;
mod registry;
pub mod transport;

pub use client::{
    LocalHostClient, LocalHostClientError, LocalHostEventStream, LocalHostEventStreamHandle,
};
pub(crate) use endpoint::new_instance_id;
pub use endpoint::{
    EndpointDescriptor, HostIdentity, LocalControlEndpoint, endpoint_path, publish_endpoint,
    read_endpoint, remove_endpoint_if_matches,
};
pub use process::process_is_alive;
pub use protocol::{
    CommandResult, ConnectionRole, ControlRequest, ControlResponse, ErrorCode, HelloRequest,
    HelloResponse, HostEventFrame, ProtocolError, RequestOrigin, RequestTimeoutProfile,
};
pub use registry::{LocalHostDiscovery, LocalHostRegistration, LocalHostRegistry};
