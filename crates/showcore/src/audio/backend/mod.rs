//! Concrete audio backends. Kept behind the `AudioBackend` trait so the core
//! stays portable: adding a Windows backend means adding a file here, nothing else.

#[cfg(feature = "cpal-backend")]
pub mod cpal_backend;

/// Probe report for diagnostics: never blocks the caller for long.
#[derive(Debug, Clone, PartialEq)]
pub struct ProbeReport {
    pub backend: String,
    pub ok: bool,
    pub detail: String,
    pub elapsed_ms: f64,
}

#[cfg(feature = "cpal-backend")]
pub use cpal_backend::CpalBackend;
