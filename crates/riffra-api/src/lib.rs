//! The Control Command contract: what a Host can be asked to do.
//!
//! [`table`] names every command once, with its params, result, and policy.
//! This module defines requests and results only; executing them is the job
//! of the Standalone dispatcher and the live Host.

mod agent_response;
pub mod client;
mod decode;
pub mod output;
pub mod params;
mod table;

pub use agent_response::compact_agent_response;
pub use decode::{CommandDecodeError, attach_input_value, decode_params, json_pointer_segment};
pub use output::{ControlOutput, ControlOutputType};
pub use table::{
    CanonicalAccess, CanonicalCommand, CommandExecutor, CommandPolicy, CommandScope,
    ControlCommand, ProjectCommand, RuntimeCommand, WebAccess, batchable_command_names,
    command_names, command_params_allow_omitted, command_params_subschema, command_scope,
    command_web_access, typescript_result_map, typescript_web_access_map, web_access_for_params,
};
