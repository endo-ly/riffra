//! Conversions from runtime subsystem failures to the shared Control protocol.

use riffra_catalog::plugins::PluginStateError;
use riffra_catalog::plugins::state_document::PluginStateDocumentError;
use riffra_control::{ErrorCode, ProtocolError};
use riffra_engine::audio::{NativeAudioError, NativeErrorDescriptor};

pub(crate) fn native_error_protocol(
    code: ErrorCode,
    descriptor: NativeErrorDescriptor,
) -> ProtocolError {
    ProtocolError::new(code, descriptor.message).with_details(serde_json::json!({
        "domain": "nativeAudio",
        "kind": descriptor.kind,
        "operation": descriptor.operation,
        "details": descriptor.details,
    }))
}

pub(crate) fn native_audio_error(error: &NativeAudioError) -> ProtocolError {
    let descriptor = error.descriptor();
    let code = match descriptor.kind.as_str() {
        "deviceLost" | "transportLost" | "generationChanged" | "process" | "safeMode" => {
            ErrorCode::RuntimeUnavailable
        }
        _ => ErrorCode::CommandFailed,
    };
    native_error_protocol(code, descriptor)
}

pub(crate) fn plugin_state_error(error: PluginStateError) -> ProtocolError {
    let code = match error {
        PluginStateError::DifferentPlugin => ErrorCode::CommandFailed,
        PluginStateError::SchemaVersion
        | PluginStateError::NonFiniteParameters
        | PluginStateError::MissingIdentifier => ErrorCode::InvalidRequest,
    };
    ProtocolError::new(code, error.to_string())
}

pub(crate) fn plugin_state_document_error(error: PluginStateDocumentError) -> ProtocolError {
    let code = match error {
        PluginStateDocumentError::Empty
        | PluginStateDocumentError::UnsupportedHostFormat
        | PluginStateDocumentError::OpaqueComponent => ErrorCode::CommandFailed,
        PluginStateDocumentError::InvalidPath(_)
        | PluginStateDocumentError::NotFound(_)
        | PluginStateDocumentError::TypeMismatch(_)
        | PluginStateDocumentError::NotXml(_)
        | PluginStateDocumentError::NotTree(_)
        | PluginStateDocumentError::MalformedXml(_)
        | PluginStateDocumentError::Xml(_) => ErrorCode::InvalidRequest,
    };
    ProtocolError::new(code, error.to_string())
}
