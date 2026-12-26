//! A full destination buffer alone does not prove that TIFF compression
//! finished cleanly. Verify exact strip expansion, checksums and end codes.

use weezl::{BitOrder, LzwStatus, decode::Decoder};

use super::super::zlib::Zlib;
use crate::{
    Result,
    job::{Job, amount, buffer},
    limit,
    read::{malformed, next, take},
    unsupported,
};

pub enum Check {
    Plain,
    PackBits,
    Lzw { decoder: Decoder, block: Vec<u8> },
    Deflate(Zlib),
}

impl Check {
    pub fn new(method: u32) -> Result<Self> {
        match method {
            1 => Ok(Self::Plain),
            32773 => Ok(Self::PackBits),
            5 => Ok(Self::Lzw {
                decoder: Decoder::with_tiff_size_switch(BitOrder::Msb, 8),
                block: buffer(32 * 1024)?,
            }),
            8 | 32946 => Ok(Self::Deflate(Zlib::new()?)),
            _ => Err(unsupported("unsupported TIFF compression")),
        }
    }

    pub fn validate(&mut self, job: &Job<'_>, mut data: &[u8], expected: u64) -> Result<()> {
        let mut left = expected;
        let mut consume = |bytes: usize| {
            left = left
                .checked_sub(amount(bytes)?)
                .ok_or_else(|| limit("TIFF strip exceeds its dimensions"))?;
            Ok(())
        };
        match self {
            Self::Plain => consume(data.len())?,
            Self::Deflate(stream) => {
                stream.reset();
                stream.push(job, data, |out| consume(out.len()))?;
                if !stream.finished() {
                    return Err(malformed());
                }
            }
            Self::Lzw { decoder, block } => {
                // weezl may read ahead by several bytes. Require the end
                // code to need the final byte of the declared strip.
                let (mut input, last) = data.split_last_chunk::<1>().ok_or_else(malformed)?;
                let mut tail = Some(last.as_slice());
                decoder.reset();
                loop {
                    job.check()?;
                    let result = decoder.decode_bytes(input, block);
                    take(&mut input, result.consumed_in)?;
                    consume(result.consumed_out)?;
                    match result.status {
                        Ok(LzwStatus::Done) if tail.is_none() && input.is_empty() => break,
                        Ok(LzwStatus::NoProgress) if input.is_empty() => {
                            input = tail.take().ok_or_else(malformed)?;
                        }
                        Ok(LzwStatus::Ok) => (),
                        _ => return Err(malformed()),
                    }
                }
            }
            Self::PackBits => {
                let mut until_check = data.len();
                while !data.is_empty() {
                    if data.len() <= until_check {
                        job.check()?;
                        until_check = data.len().saturating_sub(65_536);
                    }
                    let n = next(&mut data)?;
                    match n {
                        0..=127 => consume(take(&mut data, usize::from(n) + 1)?.len())?,
                        128 => (),
                        _ => {
                            next(&mut data)?;
                            consume(257 - usize::from(n))?;
                        }
                    }
                }
            }
        }
        if left != 0 {
            return Err(malformed());
        }
        Ok(())
    }
}
