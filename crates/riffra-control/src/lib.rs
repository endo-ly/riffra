//! Shared local control contract used by Riffra Hosts and CLI clients.
//!
//! This crate owns only protocol, endpoint, framing, local transport, and the
//! process conventions a Host and its clients agree on. It deliberately has no
//! dependency on the production Core or on any Host runtime implementation.

mod client;
mod endpoint;
mod local_files;
mod process;
mod process_log;
mod protocol;
mod registry;
pub mod transport;

pub use client::{
    HostStream, LocalHostClient, LocalHostClientError, LocalHostEventStream, LocalHostOutputStream,
    OutputFrame, StreamReader,
};
pub(crate) use endpoint::new_instance_id;
pub use endpoint::{
    EndpointDescriptor, HostIdentity, LocalControlEndpoint, endpoint_path, publish_endpoint,
    read_endpoint, remove_endpoint_if_matches,
};
pub use process::{EXIT_DATA_ROOT_IN_USE, HOST_SHUTDOWN_BUDGET, process_is_alive};
pub use process_log::{LoggedProcess, process_log_path, start_process_log};
pub use protocol::{
    CommandResult, ConnectionRole, ControlRequest, ControlResponse, ErrorCode, HelloRequest,
    HelloResponse, HostEventFrame, ProtocolError, RequestOrigin, RequestTimeoutProfile,
};
pub use registry::{LocalHostDiscovery, LocalHostRegistration, LocalHostRegistry};
