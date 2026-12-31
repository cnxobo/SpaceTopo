use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScanError {
    #[error("Administrator elevation is required to read NTFS $MFT directly")]
    ElevationRequired,

    #[error("Volume {0} is not NTFS")]
    NotNtfs(String),

    #[error("Invalid scan target: {0}")]
    InvalidTarget(String),

    #[error("Windows API error in {op}: code {code}")]
    Win32 { op: &'static str, code: u32 },

    #[error("NTFS MFT parse error: {0}")]
    NtfsFormat(String),

    #[error("Scan cancelled by user")]
    Cancelled,

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
