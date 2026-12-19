//! Random ids. The random numbers come from whoever knows the system.

use std::io;

pub type Random = fn() -> io::Result<[u8; 16]>;

/// In the form both services know (a UUID of version 4). `None` where there is no chance to
/// be had: a guessable id, or the same for everybody, is worse than nothing sent.
pub fn new(random: Random) -> Option<String> {
    let mut bytes = random().ok()?;
    if bytes == [0; 16] {
        return None;
    }
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let mut id = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        id.push_str(&format!("{byte:02x}"));
    }
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_has_the_form_of_a_uuid() {
        assert_eq!(
            new(|| Ok([0xff; 16])).as_deref(),
            Some("ffffffff-ffff-4fff-bfff-ffffffffffff")
        );
        assert_eq!(new(|| Ok([0; 16])), None);
        assert_eq!(new(|| Err(io::ErrorKind::NotFound.into())), None);
    }
}
