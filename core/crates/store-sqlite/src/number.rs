//! Numbers in a row of bytes: seven bits to a byte, the lowest first, and the top bit
//! says that more follow. Small ones, which most are, take one byte.

use crate::error::{Result, UNREADABLE};

pub fn push(list: &mut Vec<u8>, mut number: u64) {
    while number >= 0x80 {
        list.push(number as u8 | 0x80);
        number >>= 7;
    }
    list.push(number as u8);
}

/// The first one, which is taken off the list.
pub fn pull(list: &mut &[u8]) -> Result<u64> {
    let mut number = 0;
    for shift in (0..64).step_by(7) {
        let (byte, others) = list.split_first().ok_or(UNREADABLE)?;
        *list = others;
        number |= u64::from(byte & 0x7f) << shift;
        if *byte < 0x80 {
            return Ok(number);
        }
    }
    Err(UNREADABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_any_size_come_back() {
        let numbers = [0, 1, 127, 128, 16_383, 16_384, 1 << 40, u64::MAX];
        let mut list = Vec::new();
        numbers.iter().for_each(|number| push(&mut list, *number));
        let mut rest = list.as_slice();
        for number in numbers {
            assert_eq!(pull(&mut rest).unwrap(), number);
        }
        assert!(rest.is_empty());
        assert!(pull(&mut &[0x80][..]).is_err()); // cut off
        assert!(pull(&mut &[0xff; 11][..]).is_err()); // no number is that long
    }
}
