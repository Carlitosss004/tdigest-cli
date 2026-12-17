//! Compact binary serialisation of a digest.
//!
//! Layout (little endian): magic `TDG1`, compression f64, min f64, max f64,
//! centroid count u32, then `count` pairs of (mean f64, weight f64).

use crate::tdigest::{Centroid, TDigest};
use std::fmt;

const MAGIC: &[u8; 4] = b"TDG1";
const HEADER: usize = 4 + 8 + 8 + 8 + 4;

#[derive(Debug, PartialEq)]
pub enum CodecError {
    BadMagic,
    Truncated,
    TrailingBytes,
    Invalid(&'static str),
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::BadMagic => write!(f, "not a t-digest file (bad magic)"),
            CodecError::Truncated => write!(f, "t-digest file is truncated"),
            CodecError::TrailingBytes => write!(f, "unexpected trailing bytes"),
            CodecError::Invalid(m) => write!(f, "invalid t-digest data: {m}"),
        }
    }
}

impl std::error::Error for CodecError {}

pub fn encode(digest: &mut TDigest) -> Vec<u8> {
    let (min, max) = (digest.min().unwrap_or(0.0), digest.max().unwrap_or(0.0));
    let compression = digest.compression();
    let cs = digest.centroids().to_vec();
    let mut buf = Vec::with_capacity(HEADER + cs.len() * 16);
    buf.extend_from_slice(MAGIC);
    for v in [compression, min, max] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    buf.extend_from_slice(&(cs.len() as u32).to_le_bytes());
    for c in &cs {
        buf.extend_from_slice(&c.mean.to_le_bytes());
        buf.extend_from_slice(&c.weight.to_le_bytes());
    }
    buf
}

pub fn decode(bytes: &[u8]) -> Result<TDigest, CodecError> {
    if bytes.len() < 4 || &bytes[..4] != MAGIC {
        return Err(CodecError::BadMagic);
    }
    if bytes.len() < HEADER {
        return Err(CodecError::Truncated);
    }
    let f = |at: usize| f64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    let (compression, min, max) = (f(4), f(12), f(20));
    let n = u32::from_le_bytes(bytes[28..32].try_into().unwrap()) as usize;
    let need = n.checked_mul(16).and_then(|x| x.checked_add(HEADER)).ok_or(CodecError::Truncated)?;
    if bytes.len() < need {
        return Err(CodecError::Truncated);
    }
    if bytes.len() > need {
        return Err(CodecError::TrailingBytes);
    }
    if !compression.is_finite() || compression <= 0.0 {
        return Err(CodecError::Invalid("compression"));
    }
    let mut cs = Vec::with_capacity(n);
    let mut prev = f64::NEG_INFINITY;
    for i in 0..n {
        let mean = f(HEADER + i * 16);
        let weight = f(HEADER + i * 16 + 8);
        if !mean.is_finite() || !weight.is_finite() || weight <= 0.0 {
            return Err(CodecError::Invalid("centroid"));
        }
        if mean < prev {
            return Err(CodecError::Invalid("centroids not sorted"));
        }
        prev = mean;
        cs.push(Centroid { mean, weight });
    }
    if n > 0 && !(min.is_finite() && max.is_finite() && min <= max) {
        return Err(CodecError::Invalid("min/max"));
    }
    Ok(TDigest::from_parts(compression, cs, if n > 0 { min } else { f64::INFINITY }, if n > 0 { max } else { f64::NEG_INFINITY }))
}
