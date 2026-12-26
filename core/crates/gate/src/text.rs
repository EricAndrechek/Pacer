//! Bytes: what is written into a fixed place, a search, a number.

/// What is being put together in `bytes`: whether all of it fits is known at the end.
pub struct Buf<'a> {
    bytes: &'a mut [u8],
    length: usize,
    fits: bool,
}

impl<'a> Buf<'a> {
    pub fn new(bytes: &'a mut [u8]) -> Self {
        Self {
            bytes,
            length: 0,
            fits: true,
        }
    }

    pub fn add(&mut self, part: &[u8]) -> &mut Self {
        let end = self.length + part.len();
        match self.bytes.get_mut(self.length..end) {
            Some(place) => {
                place.copy_from_slice(part);
                self.length = end;
            }
            None => self.fits = false,
        }
        self
    }

    /// As `PathBuf::push` adds a part that is not a whole path: after a `/`, unless there is one.
    pub fn join(&mut self, part: &[u8]) -> &mut Self {
        if self.length > 0 && self.bytes.get(self.length - 1) != Some(&b'/') {
            self.add(b"/");
        }
        self.add(part)
    }

    pub fn number(&mut self, number: u64) -> &mut Self {
        let mut digits = [0; 20];
        let mut at = digits.len();
        let mut left = number;
        loop {
            at -= 1;
            digits[at] = b'0' + (left % 10) as u8;
            left /= 10;
            if left == 0 {
                break;
            }
        }
        self.add(digits.get(at..).unwrap_or_default())
    }

    /// The end of a record, or of a C string.
    pub fn end(&mut self) -> &mut Self {
        self.add(&[0])
    }

    /// What is free after what was written, for the system to write into; [`Self::took`] says
    /// how much it did.
    pub fn free(&mut self) -> &mut [u8] {
        self.bytes.get_mut(self.length..).unwrap_or_default()
    }

    pub fn took(&mut self, length: usize) {
        self.length = (self.length + length).min(self.bytes.len());
    }

    pub fn length(&self) -> usize {
        self.length
    }

    pub fn back_to(&mut self, length: usize) {
        self.length = self.length.min(length);
    }

    pub fn has_failed(&mut self) {
        self.fits = false;
    }

    /// All of it, if it fits.
    pub fn done(self) -> Option<&'a [u8]> {
        let Self {
            bytes,
            length,
            fits,
        } = self;
        fits.then_some(&*bytes)
            .and_then(|bytes| bytes.get(..length))
    }
}

/// Where `part` begins in `text` first.
pub fn find(text: &[u8], part: &[u8]) -> Option<usize> {
    text.windows(part.len()).position(|here| here == part)
}

/// What a `Path` shows of `path` (`Path::display`): each byte that is no UTF-8 as U+FFFD.
pub fn shown(into: &mut Buf, path: &[u8]) {
    for chunk in path.utf8_chunks() {
        into.add(chunk.valid().as_bytes());
        if !chunk.invalid().is_empty() {
            into.add("\u{FFFD}".as_bytes());
        }
    }
}

/// `bytes` as a number, as `str::parse` reads one: digits, with a `+` before them or not.
pub fn number<T: core::str::FromStr>(bytes: &[u8]) -> Option<T> {
    core::str::from_utf8(bytes).ok()?.parse().ok()
}
