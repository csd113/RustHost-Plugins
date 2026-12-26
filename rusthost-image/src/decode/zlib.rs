//! Stream a complete zlib payload through a reusable bounded window.

use miniz_oxide::{
    DataFormat, MZFlush, MZStatus,
    inflate::{
        TINFLStatus,
        stream::{InflateState, inflate},
    },
};

use crate::{
    Result,
    job::{Job, buffer},
    read::{malformed, take},
};

pub(super) struct Zlib {
    decoder: Box<InflateState>,
    block: Vec<u8>,
    finished: bool,
}

impl Zlib {
    pub fn new() -> Result<Self> {
        Ok(Self {
            decoder: InflateState::new_boxed(DataFormat::Zlib),
            block: buffer(32 * 1024)?,
            finished: false,
        })
    }

    pub const fn finished(&self) -> bool {
        self.finished
    }

    pub fn reset(&mut self) {
        self.decoder.reset(DataFormat::Zlib);
        self.finished = false;
    }

    pub fn push(
        &mut self,
        job: &Job<'_>,
        mut input: &[u8],
        mut accept: impl FnMut(&[u8]) -> Result<()>,
    ) -> Result<()> {
        // The zlib end marker can be consumed with bytes still in the
        // inflater's dictionary, even when this was the final IDAT chunk.
        while !input.is_empty()
            || (!self.finished && self.decoder.last_status() == TINFLStatus::Done)
        {
            job.check()?;
            if self.finished {
                return Err(malformed());
            }
            let result = inflate(&mut self.decoder, input, &mut self.block, MZFlush::None);
            if result.bytes_consumed == 0 && result.bytes_written == 0 {
                return Err(malformed());
            }
            take(&mut input, result.bytes_consumed)?;
            accept(
                self.block
                    .get(..result.bytes_written)
                    .ok_or_else(malformed)?,
            )?;
            match result.status {
                Ok(MZStatus::StreamEnd) => self.finished = true,
                Ok(MZStatus::Ok) => (),
                _ => return Err(malformed()),
            }
        }
        Ok(())
    }
}
