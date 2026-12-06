//! A small binary codec for saves and replays.
//!
//! Values are written little-endian at fixed width; floats as their bit
//! patterns, so a round trip is exact. Lengths are `u32`. Enums are a
//! one-byte tag followed by their fields. [`Persist`] is implemented by
//! hand or through the [`persist_struct!`] and [`persist_enum!`] macros,
//! which write fields in declaration order.
//!
//! Decoding never panics on bad input: every read checks the bytes left,
//! every length is checked against them before anything is allocated, and
//! an unknown enum tag is an error.

use crate::hash::StateHasher;

/// Bytes that could not be decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodeError {
    /// Offset into the buffer where decoding failed.
    pub offset: usize,
    pub what: String,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at byte {}", self.what, self.offset)
    }
}

impl std::error::Error for DecodeError {}

#[derive(Debug, Default)]
pub(crate) struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn u16(&mut self, v: u16) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_le_bytes());
    }

    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }

    /// A length, as a `u32`.
    ///
    /// # Panics
    ///
    /// If `n` does not fit in a `u32`.
    pub fn len(&mut self, n: usize) {
        self.u32(u32::try_from(n).expect("lengths fit in u32"));
    }

    /// A length-prefixed byte string.
    pub fn blob(&mut self, b: &[u8]) {
        self.len(b.len());
        self.bytes(b);
    }
}

pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn error(&self, what: impl Into<String>) -> DecodeError {
        DecodeError {
            offset: self.pos,
            what: what.into(),
        }
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if n > self.remaining() {
            return Err(self.error(format!(
                "truncated: {n} bytes wanted, {} left",
                self.remaining()
            )));
        }
        let b = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(b)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let b = self.bytes(N)?;
        Ok(b.try_into().expect("N bytes"))
    }

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16, DecodeError> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Result<u64, DecodeError> {
        self.array().map(u64::from_le_bytes)
    }

    /// A length of a sequence whose items take at least `min_item` bytes
    /// each, refused if the bytes left cannot hold it.
    pub fn len(&mut self, min_item: usize) -> Result<usize, DecodeError> {
        let n = self.u32()? as usize;
        if n.saturating_mul(min_item.max(1)) > self.remaining() {
            return Err(self.error(format!(
                "length {n} is more than the {} bytes left can hold",
                self.remaining()
            )));
        }
        Ok(n)
    }

    pub fn blob(&mut self) -> Result<&'a [u8], DecodeError> {
        let n = self.len(1)?;
        self.bytes(n)
    }

    pub fn bad_tag(&self, ty: &str, tag: u8) -> DecodeError {
        DecodeError {
            offset: self.pos.saturating_sub(1),
            what: format!("unknown {ty} tag {tag}"),
        }
    }
}

/// A value with a binary encoding.
pub(crate) trait Persist: Sized {
    fn put(&self, w: &mut Writer);
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError>;
}

macro_rules! persist_int {
    ($($t:ident),*) => {
        $(impl Persist for $t {
            fn put(&self, w: &mut Writer) {
                w.$t(*self);
            }
            fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                r.$t()
            }
        })*
    };
}
persist_int!(u8, u16, u32, u64);

impl Persist for f32 {
    fn put(&self, w: &mut Writer) {
        w.u32(self.to_bits());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.u32().map(f32::from_bits)
    }
}

impl Persist for bool {
    fn put(&self, w: &mut Writer) {
        w.u8(u8::from(*self));
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            t => Err(r.bad_tag("bool", t)),
        }
    }
}

impl<T: Persist> Persist for Option<T> {
    fn put(&self, w: &mut Writer) {
        match self {
            None => w.u8(0),
            Some(v) => {
                w.u8(1);
                v.put(w);
            }
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match r.u8()? {
            0 => Ok(None),
            1 => T::get(r).map(Some),
            t => Err(r.bad_tag("option", t)),
        }
    }
}

impl<T: Persist> Persist for Vec<T> {
    fn put(&self, w: &mut Writer) {
        w.len(self.len());
        for v in self {
            v.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.len(1)?;
        (0..n).map(|_| T::get(r)).collect()
    }
}

impl<T: Persist, const N: usize> Persist for [T; N] {
    fn put(&self, w: &mut Writer) {
        for v in self {
            v.put(w);
        }
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let v: Vec<T> = (0..N).map(|_| T::get(r)).collect::<Result<_, _>>()?;
        match v.try_into() {
            Ok(a) => Ok(a),
            Err(_) => unreachable!("N items read"),
        }
    }
}

impl Persist for String {
    fn put(&self, w: &mut Writer) {
        w.blob(self.as_bytes());
    }
    fn get(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let b = r.blob()?;
        String::from_utf8(b.to_vec()).map_err(|_| r.error("text is not UTF-8"))
    }
}

/// Implements [`Persist`] for a struct, field by field in the order
/// given, which should be the declaration order. Tuple structs name their
/// fields `0`, `1`, ...
macro_rules! persist_struct {
    ($t:ty { $($f:tt),* $(,)? }) => {
        impl $crate::codec::Persist for $t {
            fn put(&self, w: &mut $crate::codec::Writer) {
                $( $crate::codec::Persist::put(&self.$f, w); )*
            }
            fn get(
                r: &mut $crate::codec::Reader<'_>,
            ) -> Result<Self, $crate::codec::DecodeError> {
                Ok(Self { $( $f: $crate::codec::Persist::get(r)?, )* })
            }
        }
    };
}
pub(crate) use persist_struct;

/// Implements [`Persist`] for an enum: a tag byte, then the variant's
/// fields. Each variant is written in brace form, binding each field to a
/// name: `0 => Unit { 0: a }`, `1 => Move { units: a, target: b }`, or
/// `2 => Stop {}` for a unit variant. Tags must stay fixed once files
/// exist.
macro_rules! persist_enum {
    ($t:ty { $( $tag:literal => $v:ident { $($f:tt : $b:ident),* $(,)? } ),* $(,)? }) => {
        impl $crate::codec::Persist for $t {
            fn put(&self, w: &mut $crate::codec::Writer) {
                match self {
                    $( Self::$v { $($f: $b),* } => {
                        w.u8($tag);
                        $( $crate::codec::Persist::put($b, w); )*
                    } )*
                }
            }
            fn get(
                r: &mut $crate::codec::Reader<'_>,
            ) -> Result<Self, $crate::codec::DecodeError> {
                match r.u8()? {
                    $( $tag => Ok(Self::$v { $($f: $crate::codec::Persist::get(r)?),* }), )*
                    t => Err(r.bad_tag(stringify!($t), t)),
                }
            }
        }
    };
}
pub(crate) use persist_enum;

/// A checksum of a byte string: its length, then its bytes eight to a
/// word.
pub(crate) fn checksum(bytes: &[u8]) -> u64 {
    let mut h = StateHasher::new();
    h.write_u64(bytes.len() as u64);
    let (words, rest) = bytes.as_chunks::<8>();
    for w in words {
        h.write_u64(u64::from_le_bytes(*w));
    }
    for &b in rest {
        h.write_u8(b);
    }
    h.finish()
}

/// Run-length encoding of bytes, PackBits-style. A control byte `c`
/// below 128 is followed by `c + 1` literal bytes; `c` of 128 or more by
/// one byte repeated `c - 125` times (3 to 130).
pub(crate) fn rle_encode(data: &[u8], w: &mut Writer) {
    const MIN_RUN: usize = 3;
    const MAX_RUN: usize = 130;
    const MAX_LIT: usize = 128;
    w.len(data.len());
    let mut i = 0;
    let mut lit_start = 0;
    let flush = |w: &mut Writer, lit: &[u8]| {
        for chunk in lit.chunks(MAX_LIT) {
            w.u8((chunk.len() - 1) as u8);
            w.bytes(chunk);
        }
    };
    while i < data.len() {
        let b = data[i];
        let mut run = 1;
        while i + run < data.len() && data[i + run] == b && run < MAX_RUN {
            run += 1;
        }
        if run >= MIN_RUN {
            flush(w, &data[lit_start..i]);
            w.u8((run + 125) as u8);
            w.u8(b);
            i += run;
            lit_start = i;
        } else {
            i += run;
        }
    }
    flush(w, &data[lit_start..]);
}

pub(crate) fn rle_decode(r: &mut Reader<'_>) -> Result<Vec<u8>, DecodeError> {
    let n = r.u32()? as usize;
    // A run of 130 bytes takes 2 bytes, so `n` is bounded by what is
    // left; refuse anything past that before allocating.
    if n / 65 > r.remaining() {
        return Err(r.error(format!("run-length data of {n} bytes cannot fit")));
    }
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        let c = r.u8()?;
        if c < 128 {
            out.extend_from_slice(r.bytes(usize::from(c) + 1)?);
        } else {
            let b = r.u8()?;
            out.resize(out.len() + usize::from(c) - 125, b);
        }
    }
    if out.len() != n {
        return Err(r.error("run-length data overruns its length"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct S {
        a: u8,
        b: Vec<f32>,
        c: Option<u64>,
    }
    persist_struct!(S { a, b, c });

    #[derive(Debug, PartialEq)]
    enum E {
        A,
        B(u32, bool),
        C { x: u16 },
    }
    persist_enum!(E {
        0 => A {},
        1 => B { 0: a, 1: b },
        2 => C { x: a },
    });

    fn round<T: Persist + PartialEq + std::fmt::Debug>(v: T) {
        let mut w = Writer::new();
        v.put(&mut w);
        let mut r = Reader::new(&w.buf);
        assert_eq!(T::get(&mut r).unwrap(), v);
        assert_eq!(r.remaining(), 0);
        // Every truncation fails cleanly.
        for k in 0..w.buf.len() {
            assert!(T::get(&mut Reader::new(&w.buf[..k])).is_err(), "{k}");
        }
    }

    #[test]
    fn round_trips() {
        round(S {
            a: 7,
            b: vec![1.5, -0.0, f32::MIN_POSITIVE],
            c: Some(u64::MAX),
        });
        round(vec![E::A, E::B(9, true), E::C { x: 3 }]);
        round([Some(1u32), None]);
        round(String::from("héllo"));
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(E::get(&mut Reader::new(&[7])).is_err());
        assert!(bool::get(&mut Reader::new(&[2])).is_err());
        // A huge length is refused before allocating.
        let mut w = Writer::new();
        w.u32(u32::MAX);
        assert!(Vec::<u8>::get(&mut Reader::new(&w.buf)).is_err());
    }

    #[test]
    fn run_length() {
        let mut data = vec![0u8; 1_000];
        data.extend([1, 2, 3, 3, 4, 4, 4, 4]);
        data.extend((0..300).map(|i| (i % 7) as u8));
        data.extend([9; 131]);
        for d in [&data[..], &[], &[5], &[5, 5], &[5, 5, 5]] {
            let mut w = Writer::new();
            rle_encode(d, &mut w);
            let back = rle_decode(&mut Reader::new(&w.buf)).unwrap();
            assert_eq!(back, d);
        }
        let mut w = Writer::new();
        rle_encode(&vec![3u8; 100_000], &mut w);
        assert!(w.buf.len() < 2_000, "{}", w.buf.len());
    }
}
