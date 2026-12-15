//! External and bundled sound-resource catalogs for Riffra.
//!
//! This crate owns discovery and resolution of resources Riffra does not
//! produce itself: installed VST3 plugins (scan catalog, isolated-scanner
//! validation, and plugin-state documents) and instruments (bundled
//! definitions and user instruments). It contains no audio execution,
//! project persistence, or host lifecycle code.

pub mod instrument;
pub mod output;
pub mod plugins;
pub mod scan_protocol;
