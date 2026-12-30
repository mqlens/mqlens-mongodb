//! Small helpers for state shared between threads.

/// Lock a std mutex, mapping a poisoned lock to an error instead of panicking.
pub trait LockExt<T> {
    fn lock_safe(&self) -> Result<std::sync::MutexGuard<'_, T>, String>;
}
impl<T> LockExt<T> for std::sync::Mutex<T> {
    fn lock_safe(&self) -> Result<std::sync::MutexGuard<'_, T>, String> {
        self.lock().map_err(|_| "internal state lock poisoned".to_string())
    }
}

/// `true` iff `a` and `b` are equal, in time depending only on their length
/// — every byte pair is compared regardless of earlier mismatches, unlike
/// `PartialEq` on slices/`str` (which is free to — and in practice does —
/// return as soon as it finds a differing byte). Used to compare SHA-256
/// digests of the presented vs. expected bearer token so a network timing
/// side-channel can't help an attacker recover the token byte-by-byte.
/// Also reused by the OIDC loopback callback listener (`oidc.rs`) to
/// compare the returned `state` against the one we sent, for the same
/// reason (#430).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
