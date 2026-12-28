//! How much memory the machine has, and the limit for decodes that run at the same time.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use fm_core::{Cancel, DecodeError};

/// Main memory of the machine in bytes.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

/// Asks the system. The engine calls it on decode threads before a large allocation, so there is
/// no timer behind it.
pub type MemoryProbe = Arc<dyn Fn() -> Option<Memory> + Send + Sync>;

/// Known only on Linux, where it is a file. The other systems need a call that this crate may not
/// make, so the shell passes a probe to `Engine::set_memory_probe`.
pub fn system_memory() -> Option<Memory> {
    if cfg!(target_os = "linux") {
        parse_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
    } else {
        None
    }
}

fn parse_meminfo(text: &str) -> Option<Memory> {
    let field = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
        Some(kib * 1024)
    };
    Some(Memory {
        total: field("MemTotal:")?,
        available: field("MemAvailable:")?,
    })
}

/// Bytes for the results of running decodes. A job reserves its estimate before it allocates.
pub struct DecodeBudget {
    total: u64,
    used: Mutex<u64>,
    freed: Condvar,
}

/// Gives the bytes back when it is dropped.
pub struct Reserved {
    budget: Arc<DecodeBudget>,
    bytes: u64,
}

impl DecodeBudget {
    pub fn new(total: u64) -> Arc<Self> {
        Arc::new(Self {
            total,
            used: Mutex::new(0),
            freed: Condvar::new(),
        })
    }

    /// Waits until `bytes` fit. The picture on screen is `urgent` and may exceed the limit by one
    /// picture. A picture above the limit gets its turn when nothing else runs.
    pub fn reserve(
        self: &Arc<Self>,
        bytes: u64,
        urgent: bool,
        cancel: &Cancel,
    ) -> Result<Reserved, DecodeError> {
        let fits = |used: u64| {
            used == 0 || used.saturating_add(bytes) <= self.total || (urgent && used <= self.total)
        };
        let mut used = self.lock();
        if !fits(*used) {
            drop(used);
            let budget = Arc::downgrade(self);
            let _told = cancel.on_cancel(move || {
                if let Some(budget) = budget.upgrade() {
                    // With the lock held the waiting thread cannot be between its check and its
                    // sleep.
                    let _used = budget.lock();
                    budget.freed.notify_all();
                }
            });
            used = self.lock();
            while !fits(*used) && !cancel.is_cancelled() {
                used = self
                    .freed
                    .wait(used)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        }
        if cancel.is_cancelled() {
            return Err(DecodeError::Cancelled);
        }
        *used = used.saturating_add(bytes);
        Ok(Reserved {
            budget: Arc::clone(self),
            bytes,
        })
    }

    fn lock(&self) -> MutexGuard<'_, u64> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        let mut used = self.budget.lock();
        *used = used.saturating_sub(self.bytes);
        self.budget.freed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn meminfo_is_read_in_bytes() {
        let text = "MemTotal:       16384 kB\nMemFree:  1 kB\nMemAvailable:    8192 kB\n";
        let expected = Memory {
            total: 16 << 20,
            available: 8 << 20,
        };
        assert_eq!(parse_meminfo(text), Some(expected));
        assert_eq!(parse_meminfo("MemTotal: 1 kB\n"), None);
        assert_eq!(system_memory().is_some(), cfg!(target_os = "linux"));
    }

    #[test]
    fn only_the_focus_may_exceed_the_budget_and_only_once() {
        let budget = DecodeBudget::new(100);
        let cancel = Cancel::new();
        let neighbour = budget.reserve(90, false, &cancel).unwrap();
        let focus = budget.reserve(500, true, &cancel).unwrap();
        cancel.cancel();
        let second = budget.reserve(1, true, &cancel);
        assert!(matches!(second, Err(DecodeError::Cancelled)));
        drop((neighbour, focus));
        assert_eq!(*budget.lock(), 0);
        assert!(budget.reserve(500, false, &Cancel::new()).is_ok());
    }

    #[test]
    fn a_waiting_job_goes_on_when_memory_is_free_and_ends_when_cancelled() {
        let budget = DecodeBudget::new(100);
        let first = budget.reserve(80, false, &Cancel::new()).unwrap();
        let cancel = Cancel::new();
        thread::scope(|scope| {
            let stopped = scope.spawn(|| budget.reserve(50, false, &cancel).is_err());
            let waits = scope.spawn(|| budget.reserve(60, false, &Cancel::new()).is_ok());
            cancel.cancel();
            assert!(stopped.join().unwrap());
            drop(first);
            assert!(waits.join().unwrap());
        });
    }
}
