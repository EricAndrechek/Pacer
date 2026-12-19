//! Tells one text from another. `build.rs` has this file too.

/// FNV-1a. It tells one version from the next and keeps nobody out, so it need not be
/// more than these lines.
pub struct Mark(u64);

impl Mark {
    pub fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    pub fn add(mut self, bytes: &[u8]) -> Self {
        for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes) {
            self.0 = (self.0 ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
        self
    }

    pub fn text(&self) -> String {
        format!("{:016x}", self.0)
    }
}
