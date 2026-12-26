//! Checked reads for the small subset of container fields used before decode.

use crate::{
    Result,
    job::{length, overflow},
    unsupported,
};
use rusthost_plugin::protocol::CallError;

pub fn malformed() -> CallError {
    unsupported("malformed or truncated image")
}

pub fn at<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N]> {
    data.get(offset..)
        .and_then(|tail| tail.first_chunk())
        .copied()
        .ok_or_else(malformed)
}

pub fn byte(data: &[u8], offset: usize) -> Result<u8> {
    data.get(offset).copied().ok_or_else(malformed)
}

pub fn take<'a>(data: &mut &'a [u8], size: usize) -> Result<&'a [u8]> {
    let (head, tail) = data.split_at_checked(size).ok_or_else(malformed)?;
    *data = tail;
    Ok(head)
}

pub fn next(data: &mut &[u8]) -> Result<u8> {
    byte(take(data, 1)?, 0)
}

pub fn be32(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(at(data, offset)?))
}

pub fn le32(data: &[u8], offset: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(at(data, offset)?))
}

pub fn le16(data: &[u8], offset: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(at(data, offset)?))
}

pub fn le24(data: &[u8], offset: usize) -> Result<u32> {
    let [a, b, c] = at(data, offset)?;
    Ok(u32::from_le_bytes([a, b, c, 0]))
}

pub fn part(data: &[u8], offset: u64, size: u64) -> Result<&[u8]> {
    let end = offset.checked_add(size).ok_or_else(overflow)?;
    data.get(length(offset)?..length(end)?)
        .ok_or_else(malformed)
}
