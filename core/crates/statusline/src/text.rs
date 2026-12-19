//! Bytes: a path in a fixed buffer, two searches, a hash.

/// A path being put together in `buffer`, which is all zeros to begin with.
pub struct Path<'a> {
    buffer: &'a mut [u8],
    length: usize,
    fits: bool,
}

impl<'a> Path<'a> {
    pub fn new(buffer: &'a mut [u8]) -> Self {
        Self {
            buffer,
            length: 0,
            fits: true,
        }
    }

    pub fn add(&mut self, part: &[u8]) -> &mut Self {
        let end = self.length + part.len();
        match self.buffer.get_mut(self.length..end) {
            Some(place) => {
                place.copy_from_slice(part);
                self.length = end;
            }
            None => self.fits = false,
        }
        self
    }

    pub fn number(&mut self, number: u32) -> &mut Self {
        if number > 9 {
            self.number(number / 10);
        }
        self.add(&[b'0' + (number % 10) as u8])
    }

    /// Whether all of it is there, with a zero after it as the system wants.
    pub fn fits(&self) -> bool {
        self.fits && self.length < self.buffer.len()
    }
}

/// What follows the first `word` in `text`.
pub fn after<'a>(text: &'a [u8], word: &[u8]) -> Option<&'a [u8]> {
    let at = text.windows(word.len()).position(|part| part == word)?;
    text.get(at + word.len()..)
}

/// The object named by the last `word` in `text`, up to its closing brace. Looked for
/// from the end, where Claude Code has the one wanted here.
pub fn object_after<'a>(text: &'a [u8], word: &[u8]) -> Option<&'a [u8]> {
    let at = text.windows(word.len()).rposition(|part| part == word)?;
    let from = text.get(at..)?;
    let mut open = 0;
    let end = from.iter().position(|byte| {
        match byte {
            b'{' => open += 1,
            b'}' => open -= 1,
            _ => return false,
        }
        open <= 0
    });
    // Cut short, all that is there.
    Some(end.and_then(|end| from.get(..end)).unwrap_or(from))
}

/// FNV-1a.
pub fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, byte| {
        (hash ^ u32::from(*byte)).wrapping_mul(0x0100_0193)
    })
}
