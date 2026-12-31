use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScanPhase {
    Preparing = 0,
    Reading = 1,
    BuildingTree = 2,
    Finalizing = 3,
    Done = 4,
}

impl ScanPhase {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Preparing,
            1 => Self::Reading,
            2 => Self::BuildingTree,
            3 => Self::Finalizing,
            _ => Self::Done,
        }
    }
}

/// Lock-free progress tracker shared between background scan threads and the GPUI render loop.
#[derive(Debug, Default)]
pub struct ScanProgress {
    phase: AtomicU8,
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    items_found: AtomicU64,
    is_mft: AtomicBool,
    cancelled: AtomicBool,
}

#[derive(Debug, Clone, Copy)]
pub struct ProgressSnapshot {
    pub phase: ScanPhase,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub items_found: u64,
    pub is_mft: bool,
    pub percent: Option<f32>,
}

impl ScanProgress {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn set_phase(&self, phase: ScanPhase) {
        self.phase.store(phase as u8, Ordering::Relaxed);
    }

    #[inline]
    pub fn set_is_mft(&self, is_mft: bool) {
        self.is_mft.store(is_mft, Ordering::Relaxed);
    }

    #[inline]
    pub fn set_bytes_total(&self, total: u64) {
        self.bytes_total.store(total, Ordering::Relaxed);
    }

    #[inline]
    pub fn add_bytes_done(&self, delta: u64) {
        self.bytes_done.fetch_add(delta, Ordering::Relaxed);
    }

    #[inline]
    pub fn add_items_found(&self, delta: u64) {
        self.items_found.fetch_add(delta, Ordering::Relaxed);
    }

    #[inline]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        let phase = ScanPhase::from_u8(self.phase.load(Ordering::Relaxed));
        let bytes_done = self.bytes_done.load(Ordering::Relaxed);
        let bytes_total = self.bytes_total.load(Ordering::Relaxed);
        let items_found = self.items_found.load(Ordering::Relaxed);
        let is_mft = self.is_mft.load(Ordering::Relaxed);

        let percent = if is_mft && bytes_total > 0 {
            let p = match phase {
                ScanPhase::Preparing => 0.02,
                ScanPhase::Reading => {
                    let frac = (bytes_done as f64 / bytes_total as f64).clamp(0.0, 1.0) as f32;
                    0.02 + frac * 0.70
                }
                ScanPhase::BuildingTree => 0.80,
                ScanPhase::Finalizing => 0.93,
                ScanPhase::Done => 1.0,
            };
            Some(p)
        } else if phase == ScanPhase::Done {
            Some(1.0)
        } else {
            None
        };

        ProgressSnapshot {
            phase,
            bytes_done,
            bytes_total,
            items_found,
            is_mft,
            percent,
        }
    }
}
