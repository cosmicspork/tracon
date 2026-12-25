//! The bound on what one node's review evidence may weigh crossing the mesh.

use axum::http::StatusCode;
use serde_json::Value;

use super::api::{ApiError, ApiResult};

const REMOTE_EVIDENCE_MAX_BYTES: usize = 2 * 1024 * 1024;

/// Enforce the wire budget while serializing, without allocating a second
/// response-sized buffer merely to count it.
struct EvidenceLimit(usize);

impl std::io::Write for EvidenceLimit {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::FileTooLarge,
                "mesh evidence limit exceeded",
            )
        })?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Refuse a reply larger than the mesh carries safely, without building a
/// second copy of it to measure.
pub(crate) fn within_mesh_limit(value: &Value, what: &str) -> ApiResult<()> {
    serde_json::to_writer(EvidenceLimit(REMOTE_EVIDENCE_MAX_BYTES), value).map_err(|error| {
        if error.is_io() {
            ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("{what} exceeds the safe mesh response limit"),
            )
        } else {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
        }
    })
}
