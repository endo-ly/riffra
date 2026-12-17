//! The persisted documents of a Project: revisions, the work state, the
//! history index, and the session of a `.riffra` package.
//!
//! Every document is `{"schemaVersion": 6, ...}`. The version is read before
//! the body, so a document written in another format is reported as such
//! instead of as a corrupt one.

use super::CreativeSession;
use crate::domain::revision::{HistoryIndex, RevisionMeta, RevisionNumber};
use crate::domain::work::WorkState;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use thiserror::Error;

/// The document schema written and read by this build.
pub const DOCUMENT_SCHEMA_VERSION: u32 = 6;

/// What one revision refers to outside its own document, recorded when the
/// revision is written so that collection never reads revisions again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RevisionRefs {
    /// SHA-256 of every blob the revision refers to.
    pub blobs: Vec<String>,
    /// IDs of the Tracks and Buses the revision has.
    pub ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RevisionDocument<'a, S: Serialize + ?Sized> {
    schema_version: u32,
    meta: &'a RevisionMeta,
    session: &'a S,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OwnedRevisionDocument {
    #[serde(rename = "schemaVersion")]
    _schema_version: u32,
    meta: RevisionMeta,
    session: CreativeSession,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkDocument<'a> {
    schema_version: u32,
    work: &'a WorkState,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OwnedWorkDocument {
    #[serde(rename = "schemaVersion")]
    _schema_version: u32,
    work: WorkState,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoryDocument<'a> {
    schema_version: u32,
    history: &'a HistoryIndex,
    revisions: &'a BTreeMap<RevisionNumber, RevisionRefs>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OwnedHistoryDocument {
    #[serde(rename = "schemaVersion")]
    _schema_version: u32,
    history: HistoryIndex,
    revisions: BTreeMap<RevisionNumber, RevisionRefs>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PackageDocument<'a> {
    schema_version: u32,
    session: &'a CreativeSession,
    work: &'a WorkState,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OwnedPackageDocument {
    #[serde(rename = "schemaVersion")]
    _schema_version: u32,
    session: CreativeSession,
    work: WorkState,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentVersion {
    schema_version: Option<u32>,
}

/// A document that cannot be read by this build.
#[derive(Debug, Error)]
pub enum DocumentError {
    #[error(
        "unsupported document schema version: found {}, expected {expected}",
        found.map_or_else(|| "none".to_owned(), |version| version.to_string())
    )]
    UnsupportedSchemaVersion { found: Option<u32>, expected: u32 },
    #[error("invalid document: {0}")]
    Invalid(#[from] serde_json::Error),
}

fn decode<T: DeserializeOwned>(payload: &[u8]) -> Result<T, DocumentError> {
    let found = serde_json::from_slice::<DocumentVersion>(payload)?.schema_version;
    if found != Some(DOCUMENT_SCHEMA_VERSION) {
        return Err(DocumentError::UnsupportedSchemaVersion {
            found,
            expected: DOCUMENT_SCHEMA_VERSION,
        });
    }
    Ok(serde_json::from_slice(payload)?)
}

/// Encodes one revision.
///
/// # Errors
///
/// Returns a JSON error when the document cannot be encoded.
pub fn serialize_revision(
    meta: &RevisionMeta,
    session: &CreativeSession,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&RevisionDocument {
        schema_version: DOCUMENT_SCHEMA_VERSION,
        meta,
        session,
    })
}

/// Decodes one revision.
///
/// # Errors
///
/// Returns [`DocumentError::UnsupportedSchemaVersion`] when the version is
/// missing or not the current one, and [`DocumentError::Invalid`] when the
/// document does not match the schema.
pub fn deserialize_revision(
    payload: &[u8],
) -> Result<(RevisionMeta, CreativeSession), DocumentError> {
    let document = decode::<OwnedRevisionDocument>(payload)?;
    Ok((document.meta, document.session))
}

/// Encodes one revision with a caller-provided session representation.
///
/// # Errors
///
/// Returns a JSON error when the document cannot be encoded.
pub fn serialize_revision_json<S: Serialize + ?Sized>(
    meta: &RevisionMeta,
    session: &S,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&RevisionDocument {
        schema_version: DOCUMENT_SCHEMA_VERSION,
        meta,
        session,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OwnedRevisionJsonDocument {
    #[serde(rename = "schemaVersion")]
    _schema_version: u32,
    meta: RevisionMeta,
    session: serde_json::Value,
}

/// Decodes one revision into its metadata and session JSON value.
///
/// # Errors
///
/// Returns the same errors as [`deserialize_revision`].
pub fn deserialize_revision_json(
    payload: &[u8],
) -> Result<(RevisionMeta, serde_json::Value), DocumentError> {
    let document = decode::<OwnedRevisionJsonDocument>(payload)?;
    Ok((document.meta, document.session))
}

/// Encodes a work state.
///
/// # Errors
///
/// Returns a JSON error when the document cannot be encoded.
pub fn serialize_work(work: &WorkState) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&WorkDocument {
        schema_version: DOCUMENT_SCHEMA_VERSION,
        work,
    })
}

/// Decodes a work state.
///
/// # Errors
///
/// Returns the same errors as [`deserialize_revision`].
pub fn deserialize_work(payload: &[u8]) -> Result<WorkState, DocumentError> {
    Ok(decode::<OwnedWorkDocument>(payload)?.work)
}

/// Encodes the history index with what each revision refers to.
///
/// # Errors
///
/// Returns a JSON error when the document cannot be encoded.
pub fn serialize_history(
    history: &HistoryIndex,
    revisions: &BTreeMap<RevisionNumber, RevisionRefs>,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec(&HistoryDocument {
        schema_version: DOCUMENT_SCHEMA_VERSION,
        history,
        revisions,
    })
}

/// Decodes the history index and what each revision refers to.
///
/// # Errors
///
/// Returns the same errors as [`deserialize_revision`].
pub fn deserialize_history(
    payload: &[u8],
) -> Result<(HistoryIndex, BTreeMap<RevisionNumber, RevisionRefs>), DocumentError> {
    let document = decode::<OwnedHistoryDocument>(payload)?;
    Ok((document.history, document.revisions))
}

/// Encodes the session and work state of a `.riffra` package.
///
/// # Errors
///
/// Returns a JSON error when the document cannot be encoded.
pub fn serialize_package_session(
    session: &CreativeSession,
    work: &WorkState,
) -> Result<Vec<u8>, serde_json::Error> {
    serde_json::to_vec_pretty(&PackageDocument {
        schema_version: DOCUMENT_SCHEMA_VERSION,
        session,
        work,
    })
}

/// Decodes the session and work state of a `.riffra` package.
///
/// # Errors
///
/// Returns the same errors as [`deserialize_revision`].
pub fn deserialize_package_session(
    payload: &[u8],
) -> Result<(CreativeSession, WorkState), DocumentError> {
    let document = decode::<OwnedPackageDocument>(payload)?;
    Ok((document.session, document.work))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::revision::Origin;

    fn meta() -> RevisionMeta {
        RevisionMeta {
            number: 3,
            created_at_ms: 1_000,
            origin: Origin::Agent,
            action: "track.update".into(),
            coalesce: Some("plugin:a".into()),
            project_name: Some("Project".into()),
        }
    }

    #[test]
    fn documents_round_trip() {
        // Arrange
        let mut session = CreativeSession::new(1_000);
        session.project_name = Some("Project".into());
        let mut work = WorkState::for_song(&session);
        work.note = "note".into();
        let history = HistoryIndex::starting_at(meta());
        let revisions = BTreeMap::from([(
            3,
            RevisionRefs {
                blobs: vec!["ab".into()],
                ids: vec!["track:1".into()],
            },
        )]);

        // Act
        let revision = deserialize_revision(&serialize_revision(&meta(), &session).unwrap());
        let compact_revision = serialize_revision_json(&meta(), &session).unwrap();
        let loaded_work = deserialize_work(&serialize_work(&work).unwrap());
        let history_payload = serialize_history(&history, &revisions).unwrap();
        let loaded_history = deserialize_history(&history_payload);
        let package =
            deserialize_package_session(&serialize_package_session(&session, &work).unwrap());

        // Assert
        assert_eq!(revision.unwrap(), (meta(), session.clone()));
        assert!(!compact_revision.contains(&b'\n'));
        assert!(!history_payload.contains(&b'\n'));
        assert_eq!(loaded_work.unwrap(), work);
        assert_eq!(loaded_history.unwrap(), (history, revisions));
        assert_eq!(package.unwrap(), (session, work));
    }

    #[test]
    fn a_document_with_a_missing_or_other_version_is_unsupported() {
        // Arrange
        let session = serde_json::to_value(CreativeSession::new(1_000)).unwrap();
        let cases = [
            (
                serde_json::json!({"meta": meta(), "session": session}),
                None,
            ),
            (
                serde_json::json!({"schemaVersion": 3, "meta": meta(), "session": session}),
                Some(3),
            ),
        ];

        for (document, found) in cases {
            // Act
            let error = deserialize_revision(&serde_json::to_vec(&document).unwrap()).unwrap_err();

            // Assert
            assert!(matches!(
                error,
                DocumentError::UnsupportedSchemaVersion { found: actual, expected }
                    if actual == found && expected == DOCUMENT_SCHEMA_VERSION
            ));
        }
    }

    #[test]
    fn unknown_or_missing_session_keys_are_invalid() {
        // Arrange
        let session = serde_json::to_value(CreativeSession::new(1_000)).unwrap();
        let mut unknown = session.clone();
        unknown["settings"]["masterDbb"] = 0.into();
        let mut missing = session;
        missing.as_object_mut().unwrap().remove("arrangement");
        let cases = [
            (unknown, "unknown field `masterDbb`"),
            (missing, "missing field `arrangement`"),
        ];

        for (session, message) in cases {
            let document = serde_json::json!({
                "schemaVersion": DOCUMENT_SCHEMA_VERSION,
                "meta": meta(),
                "session": session,
            });

            // Act
            let error = deserialize_revision(&serde_json::to_vec(&document).unwrap()).unwrap_err();

            // Assert
            assert!(
                matches!(&error, DocumentError::Invalid(_)) && error.to_string().contains(message),
                "{error}"
            );
        }
    }
}
