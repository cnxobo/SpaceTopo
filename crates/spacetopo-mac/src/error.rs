use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("Full Disk Access is recommended for complete system scanning")]
    ElevationRequired,

    #[error("Invalid scan target: {0}")]
    InvalidTarget(String),

    #[error("macOS syscall error in {op}: errno {code}")]
    Syscall { op: &'static str, code: i32 },

    #[error("Scan cancelled by user")]
    Cancelled,

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
