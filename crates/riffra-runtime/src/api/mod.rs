//! The Control Command contract: what a Host can be asked to do.
//!
//! [`table`] names every command once, with its params, result, and policy.
//! This module defines requests and results only; executing them is the job
//! of the Standalone dispatcher and the live Host.

pub mod agent_response;
pub mod client;
mod decode;
pub mod output;
pub mod params;
mod policy;
mod table;

pub use agent_response::compact_agent_response;
pub use decode::{CommandDecodeError, decode_params};
pub(crate) use decode::{attach_input_value, json_pointer_segment};
pub use output::ControlOutput;
pub use policy::{CanonicalAccess, CommandExecutor, CommandPolicy, CommandScope};
pub use table::{
    CanonicalCommand, ControlCommand, ProjectCommand, RuntimeCommand, batchable_command_names,
    command_names, command_params_allow_omitted, command_params_schema, command_params_subschema,
    command_scope, typescript_result_map,
};
