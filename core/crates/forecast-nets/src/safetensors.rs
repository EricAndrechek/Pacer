//! The `.safetensors` format, read from bytes: an 8-byte little-endian length, a JSON header
//! of that length (`{name: {dtype, shape, data_offsets: [begin, end]}}`, and `__metadata__`),
//! then the tensors' bytes, little-endian, at those offsets after the header.
//!
//! A float32 tensor is read where it lies: borrowed from the bytes, with no second copy of the
//! weights. For that the bytes must start aligned to four, which [`AlignedBytes`] makes sure of
//! (a file read into a `Vec<u8>` may not be). Float16 and bfloat16 tensors, and a float32 one
//! that is not aligned, are widened into a copy.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::Error;

/// How a tensor's numbers are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dtype {
    F32,
    F16,
    BF16,
    /// Anything else, which is never read here.
    Other,
}

impl Dtype {
    fn of(name: &str) -> Self {
        match name {
            "F32" => Self::F32,
            "F16" => Self::F16,
            "BF16" => Self::BF16,
            _ => Self::Other,
        }
    }

    fn width(self) -> Option<usize> {
        match self {
            Self::F32 => Some(4),
            Self::F16 | Self::BF16 => Some(2),
            Self::Other => None,
        }
    }
}

/// A copy of some bytes in memory that starts aligned to four, so that float32 tensors of a file
/// read into it are borrowed from it and not copied again. The weights are read into the heap
/// whole, never mapped: a mapped file that is cut short or written in place while it is in use
/// ends the process or changes bytes a `&[u8]` promised would not change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlignedBytes {
    words: Vec<u32>,
    len: usize,
}

impl AlignedBytes {
    /// `bytes`, copied into a buffer of 32-bit words.
    #[must_use]
    pub fn copy_of(bytes: &[u8]) -> Self {
        let mut words = vec![0u32; bytes.len().div_ceil(4)];
        bytemuck::cast_slice_mut::<u32, u8>(&mut words)[..bytes.len()].copy_from_slice(bytes);
        Self {
            words,
            len: bytes.len(),
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &bytemuck::cast_slice::<u32, u8>(&self.words)[..self.len]
    }
}

impl AsRef<[u8]> for AlignedBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

/// One tensor of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub dtype: Dtype,
    pub shape: Vec<usize>,
    /// Its bytes, from the end of the header.
    pub begin: usize,
    pub end: usize,
}

impl Entry {
    /// How many numbers it holds.
    ///
    /// # Errors
    /// [`Error::Header`] when the shape's product does not fit a `usize`.
    pub fn count(&self) -> Result<usize, Error> {
        self.shape
            .iter()
            .try_fold(1usize, |count, side| count.checked_mul(*side))
            .ok_or(Error::Header)
    }
}

/// A file's tensors, borrowed from its bytes.
#[derive(Debug, Clone)]
pub struct SafeTensors<'a> {
    data: &'a [u8],
    entries: BTreeMap<String, Entry>,
}

impl<'a> SafeTensors<'a> {
    /// Reads the header. Every tensor it names must lie inside `bytes`, with as many bytes as
    /// its shape and type say.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, Error> {
        let (length, rest) = bytes.split_first_chunk::<8>().ok_or(Error::Truncated)?;
        let length = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| Error::Truncated)?;
        if length > rest.len() {
            return Err(Error::Truncated);
        }
        let (header, data) = rest.split_at(length);
        let Ok(Value::Object(header)) = serde_json::from_slice::<Value>(header) else {
            return Err(Error::Header);
        };
        let mut entries = BTreeMap::new();
        for (name, value) in header {
            if name == "__metadata__" {
                continue;
            }
            let entry = entry(&value).ok_or(Error::Header)?;
            if entry.end > data.len() {
                return Err(Error::Truncated);
            }
            entries.insert(name, entry);
        }
        Ok(Self { data, entries })
    }

    #[must_use]
    pub fn entries(&self) -> &BTreeMap<String, Entry> {
        &self.entries
    }

    /// How many numbers all its tensors hold.
    ///
    /// # Errors
    /// [`Error::Header`] when a count or their sum does not fit a `usize`.
    pub fn parameters(&self) -> Result<usize, Error> {
        self.entries.values().try_fold(0usize, |sum, entry| {
            sum.checked_add(entry.count()?).ok_or(Error::Header)
        })
    }

    /// The tensor `name` as float32, which must be of `shape`.
    pub fn floats(&self, name: &str, shape: &[usize]) -> Result<Cow<'a, [f32]>, Error> {
        let entry = self.entries.get(name).ok_or(Error::Tensor)?;
        if entry.shape != shape {
            return Err(Error::Tensor);
        }
        let bytes = &self.data[entry.begin..entry.end];
        Ok(match entry.dtype {
            Dtype::F32 => in_place(bytes).map_or_else(
                || {
                    Cow::Owned(
                        bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|four| f32::from_le_bytes(*four))
                            .collect(),
                    )
                },
                Cow::Borrowed,
            ),
            Dtype::F16 => Cow::Owned(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|two| half_to_f32(u16::from_le_bytes(*two)))
                    .collect(),
            ),
            Dtype::BF16 => Cow::Owned(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|two| f32::from_bits(u32::from(u16::from_le_bytes(*two)) << 16))
                    .collect(),
            ),
            Dtype::Other => return Err(Error::Dtype),
        })
    }
}

/// The bytes as the floats they are, where they lie: when they are aligned, and this machine
/// keeps its numbers little-endian as the format does.
fn in_place(bytes: &[u8]) -> Option<&[f32]> {
    if cfg!(target_endian = "little") {
        bytemuck::try_cast_slice(bytes).ok()
    } else {
        None
    }
}

fn entry(value: &Value) -> Option<Entry> {
    let dtype = Dtype::of(value.get("dtype")?.as_str()?);
    let shape = value
        .get("shape")?
        .as_array()?
        .iter()
        .map(|side| usize::try_from(side.as_u64()?).ok())
        .collect::<Option<Vec<_>>>()?;
    let offsets = value.get("data_offsets")?.as_array()?;
    let [begin, end] = offsets.as_slice() else {
        return None;
    };
    let begin = usize::try_from(begin.as_u64()?).ok()?;
    let end = usize::try_from(end.as_u64()?).ok()?;
    if begin > end {
        return None;
    }
    let count = shape
        .iter()
        .try_fold(1usize, |count, side| count.checked_mul(*side))?;
    if let Some(width) = dtype.width()
        && count.checked_mul(width)? != end - begin
    {
        return None;
    }
    Some(Entry {
        dtype,
        shape,
        begin,
        end,
    })
}

/// IEEE 754 binary16 to float32, exactly.
#[must_use]
pub fn half_to_f32(half: u16) -> f32 {
    let sign = u32::from(half & 0x8000) << 16;
    let exponent = u32::from((half >> 10) & 0x1f);
    let mantissa = u32::from(half & 0x3ff);
    match exponent {
        0 if mantissa == 0 => f32::from_bits(sign),
        // Subnormal: mantissa · 2^-24, exactly representable in float32.
        0 => {
            let value = mantissa as f32 * f32::from_bits(0x3380_0000);
            if sign == 0 { value } else { -value }
        }
        0x1f => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | (mantissa << 13)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of the given header (padded with spaces to 8 bytes, as the format's writer does)
    /// and data.
    fn file(header: &str, data: &[u8]) -> Vec<u8> {
        let mut header = header.as_bytes().to_vec();
        while !header.len().is_multiple_of(8) {
            header.push(b' ');
        }
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend(header);
        bytes.extend(data);
        bytes
    }

    fn le(values: &[f32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    #[test]
    fn a_float_tensor_is_read_where_it_lies() {
        let bytes = file(
            r#"{"__metadata__":{"format":"pt"},"w":{"dtype":"F32","shape":[2,3],"data_offsets":[0,24]},"b":{"dtype":"F32","shape":[1],"data_offsets":[24,28]}}"#,
            &le(&[1.0, -2.0, 3.5, 0.25, 1e-7, -0.0, 42.0]),
        );
        let file = SafeTensors::parse(&bytes).unwrap();
        assert_eq!(file.parameters(), Ok(7));
        let w = file.floats("w", &[2, 3]).unwrap();
        assert_eq!(&*w, &[1.0, -2.0, 3.5, 0.25, 1e-7, -0.0]);
        assert!(matches!(w, Cow::Borrowed(_)));
        assert_eq!(&*file.floats("b", &[1]).unwrap(), &[42.0]);
    }

    #[test]
    fn an_unaligned_float_tensor_is_copied() {
        // One byte of a u8 tensor first, so the floats start at an odd offset.
        let mut data = vec![7u8];
        data.extend(le(&[1.5, -3.0]));
        let bytes = file(
            r#"{"x":{"dtype":"U8","shape":[1],"data_offsets":[0,1]},"w":{"dtype":"F32","shape":[2],"data_offsets":[1,9]}}"#,
            &data,
        );
        let file = SafeTensors::parse(&bytes).unwrap();
        let w = file.floats("w", &[2]).unwrap();
        assert_eq!(&*w, &[1.5, -3.0]);
        assert!(matches!(w, Cow::Owned(_)));
        assert_eq!(file.floats("x", &[1]), Err(Error::Dtype));
    }

    #[test]
    fn a_shifted_buffer_is_copied_aligned_and_read_in_place() {
        let bytes = file(
            r#"{"w":{"dtype":"F32","shape":[3],"data_offsets":[0,12]}}"#,
            &le(&[1.0, 2.0, 3.0]),
        );
        // The same bytes one byte into a buffer: the data cannot be aligned there.
        let mut shifted = vec![0u8];
        shifted.extend(&bytes);
        let at_odd = SafeTensors::parse(&shifted[1..]).unwrap();
        let w = at_odd.floats("w", &[3]).unwrap();
        assert_eq!(&*w, &[1.0, 2.0, 3.0]);
        // Whether the data of this one is aligned depends on the allocator: either way it reads.
        // After a copy into aligned words it is borrowed, at any offset the header leaves.
        let copy = AlignedBytes::copy_of(&shifted[1..]);
        assert_eq!(copy.as_bytes(), bytes.as_slice());
        assert_eq!(copy.as_bytes().as_ptr().align_offset(4), 0);
        let again = SafeTensors::parse(copy.as_bytes()).unwrap();
        let w = again.floats("w", &[3]).unwrap();
        assert_eq!(&*w, &[1.0, 2.0, 3.0]);
        assert!(matches!(w, Cow::Borrowed(_)));
        assert!(AlignedBytes::copy_of(&[]).as_bytes().is_empty());
        assert_eq!(AlignedBytes::copy_of(&[1, 2, 3]).as_bytes(), &[1, 2, 3]);
    }

    #[test]
    fn counts_that_do_not_fit_are_an_error_and_not_a_wrap() {
        let big = Entry {
            dtype: Dtype::Other,
            shape: vec![usize::MAX, 2],
            begin: 0,
            end: 0,
        };
        assert_eq!(big.count(), Err(Error::Header));
        let mut entries = BTreeMap::new();
        for name in ["a", "b"] {
            entries.insert(
                name.to_string(),
                Entry {
                    dtype: Dtype::Other,
                    shape: vec![usize::MAX],
                    begin: 0,
                    end: 0,
                },
            );
        }
        let file = SafeTensors { data: &[], entries };
        assert_eq!(file.parameters(), Err(Error::Header));
    }

    #[test]
    fn half_floats_are_widened_exactly() {
        // 1, -2, 65504 (the largest), 2^-24 (the smallest subnormal), inf; bf16 1.5 and -0.
        let halves: [u16; 5] = [0x3c00, 0xc000, 0x7bff, 0x0001, 0x7c00];
        let brains: [u16; 2] = [0x3fc0, 0x8000];
        let mut data: Vec<u8> = halves.iter().flat_map(|h| h.to_le_bytes()).collect();
        data.extend(brains.iter().flat_map(|h| h.to_le_bytes()));
        let bytes = file(
            r#"{"h":{"dtype":"F16","shape":[5],"data_offsets":[0,10]},"b":{"dtype":"BF16","shape":[2],"data_offsets":[10,14]}}"#,
            &data,
        );
        let file = SafeTensors::parse(&bytes).unwrap();
        assert_eq!(
            &*file.floats("h", &[5]).unwrap(),
            &[1.0, -2.0, 65504.0, 2f32.powi(-24), f32::INFINITY]
        );
        let b = file.floats("b", &[2]).unwrap();
        assert_eq!(b[0], 1.5);
        assert!(b[1] == 0.0 && b[1].is_sign_negative());
        assert!(half_to_f32(0x7e00).is_nan());
        assert_eq!(half_to_f32(0x0200), 2f32.powi(-15)); // the largest-but-one subnormal's half
    }

    #[test]
    fn a_tensor_is_found_only_by_its_name_and_shape() {
        let bytes = file(
            r#"{"w":{"dtype":"F32","shape":[2,2],"data_offsets":[0,16]}}"#,
            &le(&[1.0; 4]),
        );
        let file = SafeTensors::parse(&bytes).unwrap();
        assert_eq!(file.floats("v", &[2, 2]), Err(Error::Tensor));
        assert_eq!(file.floats("w", &[4]), Err(Error::Tensor));
        assert_eq!(file.floats("w", &[2, 2]).unwrap().len(), 4);
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let good = r#"{"w":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}"#;
        // Shorter than its length, than its header, than its tensors.
        assert_eq!(
            SafeTensors::parse(&[1, 0, 0]).map(|_| ()),
            Err(Error::Truncated)
        );
        let mut short = file(good, &le(&[1.0, 2.0]));
        short.truncate(20);
        assert_eq!(
            SafeTensors::parse(&short).map(|_| ()),
            Err(Error::Truncated)
        );
        let cut = file(good, &le(&[1.0]));
        assert_eq!(SafeTensors::parse(&cut).map(|_| ()), Err(Error::Truncated));
        for header in [
            "not json",
            "[1,2]",
            r#"{"w":{"dtype":"F32","shape":[2],"data_offsets":[8,0]}}"#,
            r#"{"w":{"dtype":"F32","shape":[3],"data_offsets":[0,8]}}"#,
            r#"{"w":{"dtype":"F32","shape":[-2],"data_offsets":[0,8]}}"#,
            r#"{"w":{"dtype":"F32","shape":[2],"data_offsets":[0]}}"#,
            r#"{"w":{"shape":[2],"data_offsets":[0,8]}}"#,
            r#"{"w":{"dtype":"F32","shape":[4294967296,4294967296],"data_offsets":[0,8]}}"#,
        ] {
            let bytes = file(header, &le(&[1.0, 2.0]));
            assert_eq!(
                SafeTensors::parse(&bytes).map(|_| ()),
                Err(Error::Header),
                "{header}"
            );
        }
        // A length past the end of a 64-bit number of bytes.
        let mut huge = u64::MAX.to_le_bytes().to_vec();
        huge.extend(b"{}");
        assert_eq!(SafeTensors::parse(&huge).map(|_| ()), Err(Error::Truncated));
    }
}
