//! Bounded assembly for a single authorized category. The regular desktop
//! picker already has complete byte slices and does not need this adapter.
use crate::Error;
use rustriva_edge_import::MAX_BYTES;
use sha2::{Digest, Sha256};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Favorites,
    Session,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Transfer {
    pub source: u128,
    pub capture: u128,
    pub category: Category,
    pub version: u8,
    pub total_bytes: usize,
    pub total_chunks: usize,
    pub digest: [u8; 32],
}

pub struct Chunk<'a> {
    pub transfer: Transfer,
    pub index: usize,
    pub bytes: &'a [u8],
}

/// Assemble only a complete transfer, allowing one identical retry per
/// index. An error drops all staged state. The digest checks completeness.
/// The caller separately controls which source was authorized.
pub fn assemble<'a>(
    expected: Transfer,
    chunks: impl IntoIterator<Item = Chunk<'a>>,
    deadline: Instant,
) -> Result<Vec<u8>, Error> {
    if expected.source == 0
        || expected.capture == 0
        || expected.version != 1
        || !(1..=MAX_BYTES).contains(&expected.total_bytes)
        || !(1..=4096.min(expected.total_bytes)).contains(&expected.total_chunks)
    {
        return Err(Error::Invalid);
    }
    let mut parts = vec![None; expected.total_chunks];
    let mut received = 0;
    for chunk in chunks {
        if Instant::now() >= deadline {
            return Err(Error::Expired);
        }
        if chunk.transfer != expected || chunk.bytes.is_empty() {
            return Err(Error::Invalid);
        }
        let slot = parts.get_mut(chunk.index).ok_or(Error::Invalid)?;
        match slot {
            None => {
                if chunk.bytes.len() > expected.total_bytes - received {
                    return Err(Error::Invalid);
                }
                received += chunk.bytes.len();
                *slot = Some((chunk.bytes, false));
            }
            Some((prior, repeated)) if !*repeated && *prior == chunk.bytes => {
                *repeated = true;
            }
            Some(_) => return Err(Error::Invalid),
        }
    }
    if received != expected.total_bytes {
        return Err(Error::Invalid);
    }
    let mut result = Vec::with_capacity(received);
    for part in parts {
        result.extend_from_slice(part.ok_or(Error::Invalid)?.0);
    }
    if <[u8; 32]>::from(Sha256::digest(&result)) != expected.digest {
        return Err(Error::Invalid);
    }
    if Instant::now() >= deadline {
        return Err(Error::Expired);
    }
    Ok(result)
}
