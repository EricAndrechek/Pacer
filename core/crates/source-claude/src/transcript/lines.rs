//! The complete lines of a file from a given place on, in bounded memory.

use std::io::{self, Read, Seek, SeekFrom};

use memchr::memchr;
use sha2::{Digest, Sha256};

/// Read at a time, at the most. Reads of a quarter of this to four times it are equally fast.
const CHUNK: usize = 1 << 20;

/// Read first, and twice as much each time that a read came back full. What a session wrote
/// since the last look is a few kilobytes, and thirty of them are looked at every few
/// seconds: with room for two megabytes each, that was megabytes taken, cleared and given
/// back for every file, which an allocator holds on to for a while (14 MB of a Mac's
/// footprint with seven readers).
const FIRST: usize = 64 << 10;

/// A line longer than this is let go: what a request used is in the first few
/// kilobytes around its text, and no answer is this long.
const LONGEST: usize = 64 << 20;

/// How much of what came before a place tells it from the same place in another
/// file. A line's end holds its ids and its time, so this is never the same twice.
const TAIL: usize = 1024;

pub struct Lines<F> {
    file: F,
    /// Up to `next`, bytes already handed over, of which the last [`TAIL`] are
    /// kept; from there up to `filled`, those still to look at.
    buffer: Vec<u8>,
    next: usize,
    filled: usize,
    /// No line ends between `next` and here.
    searched: usize,
    /// How much the next read asks for.
    step: usize,
    /// Where `next` is in the file, or where the line being let go begins.
    offset: u64,
    /// The part of an overlong line that is gone from the buffer, and the
    /// [`Lines::tail`] from before that line.
    let_go: Option<(u64, String)>,
    longest: usize,
}

#[derive(Debug, PartialEq)]
pub enum Found<'a> {
    Line(&'a [u8]),
    TooLong,
}

impl<F: Read + Seek> Lines<F> {
    /// Goes on after the first `offset` bytes, which a line's end must close.
    /// `None` when the file is shorter than that.
    #[cfg(test)]
    pub fn resume(file: F, offset: u64) -> io::Result<Option<Self>> {
        Self::resume_in(file, offset, Vec::new())
    }

    /// [`Lines::resume`] in the memory that another file was read in ([`Lines::into_buffer`]),
    /// so that many small files take it once.
    pub fn resume_in(mut file: F, offset: u64, mut buffer: Vec<u8>) -> io::Result<Option<Self>> {
        let kept = usize::try_from(offset).unwrap_or(TAIL).min(TAIL);
        file.seek(SeekFrom::Start(offset - kept as u64))?;
        // The same for every place in a file, so that the next one needs no more.
        if buffer.len() < TAIL + FIRST {
            buffer.resize(TAIL + FIRST, 0);
        }
        match file.read_exact(&mut buffer[..kept]) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        }
        Ok(Some(Self {
            file,
            buffer,
            next: kept,
            filled: kept,
            searched: kept,
            step: FIRST,
            offset,
            let_go: None,
            longest: LONGEST,
        }))
    }

    /// The end of the last complete line handed over. What follows it is a line
    /// still being written.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// The memory it read in, for the next file ([`Lines::resume_in`]). Not what a file with
    /// long lines made of it: that is given back.
    pub fn into_buffer(self) -> Vec<u8> {
        match self.buffer.len() <= TAIL + 2 * CHUNK {
            true => self.buffer,
            false => Vec::new(),
        }
    }

    /// A fingerprint of the bytes just before [`Lines::offset`].
    pub fn tail(&self) -> String {
        match &self.let_go {
            Some((_, before)) => before.clone(),
            None => fingerprint(&self.buffer[self.next.saturating_sub(TAIL)..self.next]),
        }
    }

    /// Whether something stands behind the last line that has an end, once there is no more.
    pub fn is_unfinished(&self) -> bool {
        let rest = &self.buffer[self.next..self.filled];
        self.let_go.is_some() || !rest.trim_ascii().is_empty()
    }

    /// The next complete line, without its end. `None` when there is no more.
    pub fn next_line(&mut self) -> io::Result<Option<Found<'_>>> {
        loop {
            if let Some(end) = memchr(b'\n', &self.buffer[self.searched..self.filled]) {
                let (start, end) = (self.next, self.searched + end);
                self.next = end + 1;
                self.searched = self.next;
                self.offset += (self.next - start) as u64;
                return Ok(Some(match self.let_go.take() {
                    Some((gone, _)) => {
                        self.offset += gone;
                        Found::TooLong
                    }
                    None => Found::Line(&self.buffer[start..end]),
                }));
            }
            self.searched = self.filled;
            if self.filled - self.next > self.longest || self.let_go.is_some() {
                let tail = self.tail();
                let (gone, _) = self.let_go.get_or_insert((0, tail));
                *gone += (self.filled - self.next) as u64;
                self.next = self.filled;
            }
            if !self.fill()? {
                return Ok(None);
            }
        }
    }

    /// Reads more. False at the end of the file.
    fn fill(&mut self) -> io::Result<bool> {
        let unneeded = self.next.saturating_sub(TAIL);
        if unneeded > 0 {
            self.buffer.copy_within(unneeded..self.filled, 0);
            self.next -= unneeded;
            self.filled -= unneeded;
            self.searched -= unneeded;
        }
        while self.buffer.len() - self.filled < self.step {
            self.buffer.resize(self.buffer.len() * 2, 0);
        }
        loop {
            match self
                .file
                .read(&mut self.buffer[self.filled..self.filled + self.step])
            {
                Ok(got) => {
                    self.filled += got;
                    // There is more where that came from.
                    if got == self.step {
                        self.step = (self.step * 2).min(CHUNK);
                    }
                    return Ok(got > 0);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

/// 128 bits of it, which no two things read by one Pacer will share.
pub fn fingerprint(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// Hands over a few bytes at a time, as a slow disk or a pipe may.
    struct Dribble(Cursor<Vec<u8>>, usize);

    impl Read for Dribble {
        fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
            let most = into.len().min(self.1);
            self.0.read(&mut into[..most])
        }
    }

    impl Seek for Dribble {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    fn all(
        text: &[u8],
        from: u64,
        at_a_time: usize,
        longest: usize,
    ) -> (Vec<Option<Vec<u8>>>, u64) {
        let file = Dribble(Cursor::new(text.to_vec()), at_a_time);
        let mut lines = Lines::resume(file, from).unwrap().unwrap();
        lines.longest = longest;
        let mut found = Vec::new();
        while let Some(line) = lines.next_line().unwrap() {
            found.push(match line {
                Found::Line(line) => Some(line.to_vec()),
                Found::TooLong => None,
            });
            let end = lines.offset() as usize;
            let before = &text[end.saturating_sub(TAIL)..end];
            if lines.let_go.is_none() {
                assert_eq!(lines.tail(), fingerprint(before), "{end}");
            }
        }
        (found, lines.offset())
    }

    #[test]
    fn every_complete_line_comes_once_whatever_the_reads() {
        let text: Vec<u8> = (0..100_usize)
            .flat_map(|n| [vec![b'a' + (n % 26) as u8; n * 7 % 90], vec![b'\n']].concat())
            .chain(*b"half a line")
            .collect();
        let complete = text.len() - "half a line".len();
        let expected: Vec<_> = text[..complete]
            .split_inclusive(|byte| *byte == b'\n')
            .map(|line| Some(line[..line.len() - 1].to_vec()))
            .collect();
        for at_a_time in [1, 2, 3, 64, 1000, CHUNK] {
            let (found, offset) = all(&text, 0, at_a_time, LONGEST);
            assert_eq!(found, expected);
            assert_eq!(offset, complete as u64);
        }
        // From the end of any line on.
        let mut start = 0;
        for (index, line) in expected.iter().flatten().enumerate() {
            start += line.len() + 1;
            let (found, _) = all(&text, start as u64, CHUNK, LONGEST);
            assert_eq!(found, expected[index + 1..]);
        }
    }

    #[test]
    fn a_line_across_and_at_the_end_of_a_read() {
        for length in [CHUNK - 2, CHUNK - 1, CHUNK, CHUNK + 1, 5 * CHUNK] {
            let text = [vec![b'x'; length], b"\nnext\n".to_vec()].concat();
            let (found, offset) = all(&text, 0, CHUNK, LONGEST);
            assert_eq!(found, [Some(vec![b'x'; length]), Some(b"next".to_vec())]);
            assert_eq!(offset, text.len() as u64);
        }
    }

    /// The first reads are short, and each that comes back full is followed by one twice as
    /// long: a line is whole wherever in them it ends.
    #[test]
    fn a_line_across_the_short_reads_that_a_file_begins_with() {
        for length in [
            FIRST - 2,
            FIRST - 1,
            FIRST,
            FIRST + 1,
            3 * FIRST - 1,
            3 * FIRST,
            7 * FIRST,
        ] {
            let text = [vec![b'x'; length], b"\nnext\n".to_vec()].concat();
            let (found, offset) = all(&text, 0, CHUNK, LONGEST);
            assert_eq!(found, [Some(vec![b'x'; length]), Some(b"next".to_vec())]);
            assert_eq!(offset, text.len() as u64);
        }
    }

    /// A file with a few new lines takes what it reads first and no more, and the next one
    /// is read in the same memory, with nothing of the one before in it.
    #[test]
    fn many_files_are_read_in_the_memory_of_the_first() {
        let first = [vec![b'a'; 3000], b"\nlast of the first\n".to_vec()].concat();
        let mut lines = Lines::resume(Cursor::new(first), 0).unwrap().unwrap();
        while lines.next_line().unwrap().is_some() {}
        let buffer = lines.into_buffer();
        assert_eq!(buffer.len(), TAIL + FIRST);
        let place = buffer.as_ptr();

        let second = b"one\ntwo\nhalf".to_vec();
        let mut lines = Lines::resume_in(Cursor::new(second), 4, buffer)
            .unwrap()
            .unwrap();
        assert_eq!(lines.tail(), fingerprint(b"one\n"));
        assert_eq!(lines.next_line().unwrap(), Some(Found::Line(b"two")));
        assert_eq!(lines.next_line().unwrap(), None);
        assert!(lines.is_unfinished());
        assert_eq!(lines.offset(), 8);
        let buffer = lines.into_buffer();
        assert_eq!((buffer.len(), buffer.as_ptr()), (TAIL + FIRST, place));
    }

    /// What a file with long lines made of it is not kept for the files after it.
    #[test]
    fn the_memory_of_a_file_with_long_lines_is_given_back() {
        let text = [vec![b'x'; 3 * CHUNK], b"\n".to_vec()].concat();
        let mut lines = Lines::resume(Cursor::new(text), 0).unwrap().unwrap();
        assert!(
            matches!(lines.next_line().unwrap(), Some(Found::Line(line)) if line.len() == 3 * CHUNK)
        );
        assert_eq!(lines.into_buffer(), Vec::<u8>::new());
    }

    #[test]
    fn an_overlong_line_is_let_go_and_the_next_one_read() {
        let text = [b"one\n".to_vec(), vec![b'x'; 5000], b"\ntwo\n".to_vec()].concat();
        for at_a_time in [1, 700, CHUNK] {
            let (found, offset) = all(&text, 0, at_a_time, 2000);
            let long = (at_a_time == CHUNK).then(|| vec![b'x'; 5000]);
            assert_eq!(found, [Some(b"one".to_vec()), long, Some(b"two".to_vec())]);
            assert_eq!(offset, text.len() as u64);
        }
        // Still being written: the place stays before it.
        let (found, offset) = all(&text[..4000], 0, 700, 2000);
        assert_eq!((found.len(), offset), (1, 4));
    }

    #[test]
    fn a_place_past_the_end_is_no_place() {
        let resume = |offset| Lines::resume(Cursor::new(b"abc\n".to_vec()), offset).unwrap();
        assert!(resume(4).is_some());
        assert!(resume(5).is_none());
        assert!(resume(1 << 40).is_none());
    }
}
