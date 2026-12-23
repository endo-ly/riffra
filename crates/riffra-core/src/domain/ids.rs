//! Strongly typed identifiers for canonical production entities.

use crate::DomainError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use ts_rs::TS;

fn validate_id(kind: &str, value: &str) -> Result<(), DomainError> {
    if value.trim().is_empty() {
        return Err(DomainError::InvalidId {
            kind: kind.to_owned(),
            reason: "must not be empty".into(),
        });
    }
    if value.chars().any(char::is_control) {
        return Err(DomainError::InvalidId {
            kind: kind.to_owned(),
            reason: "must not contain control characters".into(),
        });
    }
    Ok(())
}

// ts-rs 12 accepts only a string literal in `#[ts(type = ...)]`, so each ID
// supplies its full TypeScript brand expression.
macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident, $kind:literal, $ts_type:literal) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Debug,
            Eq,
            PartialEq,
            Ord,
            PartialOrd,
            Hash,
            Serialize,
            Deserialize,
            TS,
            schemars::JsonSchema,
        )]
        #[serde(try_from = "String")]
        #[ts(type = $ts_type)]
        pub struct $name(String);

        impl $name {
            /// Creates an identifier from a non-empty value without control characters.
            ///
            /// # Errors
            /// Returns [`DomainError::InvalidId`] when the value is blank or
            /// contains a control character.
            pub fn new(value: impl Into<String>) -> Result<Self, DomainError> {
                let value = value.into();
                validate_id($kind, &value)?;
                Ok(Self(value))
            }

            /// Returns the identifier as a string slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub(crate) fn validate(&self) -> Result<(), DomainError> {
                validate_id($kind, &self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(&self.0)
            }
        }

        impl TryFrom<String> for $name {
            type Error = DomainError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = DomainError;

            fn try_from(value: &str) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl FromStr for $name {
            type Err = DomainError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }
    };
}

define_id! {
    /// Stable identifier of a timeline Track.
    TrackId, "track", "string & { readonly __brand: 'TrackId' }"
}

define_id! {
    /// Stable identifier of an Audio Clip or MIDI Clip.
    ClipId, "clip", "string & { readonly __brand: 'ClipId' }"
}

define_id! {
    /// Stable identifier of an effect device or instrument device.
    DeviceId, "device", "string & { readonly __brand: 'DeviceId' }"
}

define_id! {
    /// Stable identifier of a parallel Send.
    SendId, "send", "string & { readonly __brand: 'SendId' }"
}

define_id! {
    /// Stable identifier of a Sidechain Send.
    SidechainSendId, "sidechain send", "string & { readonly __brand: 'SidechainSendId' }"
}

define_id! {
    /// Stable identifier of a Recording Take.
    TakeId, "take", "string & { readonly __brand: 'TakeId' }"
}

define_id! {
    /// Stable identifier of a Recording Session.
    RecordingSessionId, "recording session", "string & { readonly __brand: 'RecordingSessionId' }"
}

define_id! {
    /// Stable identifier of an Automation Lane.
    AutomationLaneId, "automation lane", "string & { readonly __brand: 'AutomationLaneId' }"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_require_non_empty_text_without_control_characters() {
        assert!(TrackId::new("track:drums").is_ok());
        assert!(ClipId::from_str("clip:1").is_ok());
        assert!(matches!(
            TrackId::new(" "),
            Err(DomainError::InvalidId { .. })
        ));
        assert!(matches!(
            TrackId::new("track:\n1"),
            Err(DomainError::InvalidId { .. })
        ));
        assert!(DeviceId::try_from(String::new()).is_err());
        assert!(SendId::try_from("send:aux").is_ok());
    }

    #[test]
    fn identifiers_serialize_as_plain_strings() {
        let id = SidechainSendId::new("sidechain:1").unwrap();
        let encoded = serde_json::to_string(&id).unwrap();
        let decoded: SidechainSendId = serde_json::from_str(&encoded).unwrap();

        assert_eq!(encoded, "\"sidechain:1\"");
        assert_eq!(decoded, id);
        assert_eq!(id.to_string(), "sidechain:1");
        assert_eq!(id.as_str(), "sidechain:1");
    }

    #[test]
    fn identifiers_reject_invalid_deserialized_values() {
        assert!(serde_json::from_str::<TrackId>("\"\"").is_err());
        assert!(serde_json::from_str::<DeviceId>("\"device:\\n1\"").is_err());
        assert_eq!(
            serde_json::from_str::<ClipId>("\"clip:1\"").unwrap(),
            ClipId::new("clip:1").unwrap()
        );
    }
}
