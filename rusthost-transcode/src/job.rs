//! The host controls scheduling. Each handler snapshots the budgets it uses
//! and does all of its media work synchronously before returning.

use std::time::{Duration, Instant};

use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};
use serde::Deserialize;

pub type Result<T> = std::result::Result<T, CallError>;

pub fn invalid(message: &'static str) -> CallError {
    CallError::new(code::INVALID_ARGUMENTS, message)
}

pub fn unsupported(message: &'static str) -> CallError {
    CallError::new(code::UNSUPPORTED_INPUT, message)
}

pub fn limit(message: &'static str) -> CallError {
    CallError::new(code::LIMIT_EXCEEDED, message)
}

pub fn internal(message: &'static str) -> CallError {
    CallError::new(code::INTERNAL, message)
}

// Codec and OS details can contain paths, tags or arbitrary input bytes.
pub fn decode_error(error: oxideav_core::Error) -> CallError {
    use oxideav_core::Error;
    match error {
        Error::ResourceExhausted(_) => limit("Decoder resource limit exceeded"),
        Error::Unsupported(_) | Error::FormatNotFound(_) | Error::CodecNotFound(_) => {
            unsupported("Unsupported container or codec feature")
        }
        Error::Io(e) => read_error(&e),
        _ => unsupported("Malformed or incomplete media"),
    }
}

pub fn read_error(error: &std::io::Error) -> CallError {
    match error.kind() {
        std::io::ErrorKind::FileTooLarge => limit("Media read budget exceeded"),
        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::InvalidData => {
            unsupported("Incomplete or invalid media")
        }
        _ => invalid("Cannot read the approved source file"),
    }
}

pub fn encode_error(error: oxideav_core::Error) -> CallError {
    match error {
        oxideav_core::Error::Io(e) => write_error(&e),
        oxideav_core::Error::ResourceExhausted(_) => limit("Encoder resource limit exceeded"),
        _ => internal("Could not encode or finalize this stream"),
    }
}

pub fn write_error(error: &std::io::Error) -> CallError {
    match error.kind() {
        std::io::ErrorKind::FileTooLarge => limit("Output exceeds max_job_output"),
        std::io::ErrorKind::AlreadyExists => invalid("Output already exists"),
        _ => internal("Cannot write or publish the converted file"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    #[serde(rename = "max_input_mib")]
    pub input_mib: u32,
    #[serde(rename = "max_duration_seconds")]
    pub duration_seconds: u32,
    #[serde(rename = "max_pixels")]
    pub pixels: u32,
    #[serde(rename = "max_waveform_bins")]
    pub waveform_bins: u32,
}

pub struct Job<'a> {
    pub call: &'a Call,
    pub settings: Settings,
    pub threads: usize,
}

impl<'a> Job<'a> {
    pub fn start(call: &'a Call) -> Result<Self> {
        let settings: Settings = call
            .settings()
            .map_err(|_error| invalid("Invalid Transcode settings"))?;
        let workers = call.worker_threads();
        if !(1..=512).contains(&settings.input_mib)
            || !(1..=3600).contains(&settings.duration_seconds)
            || !(256..=2_073_600).contains(&settings.pixels)
            || !(1..=8192).contains(&settings.waveform_bins)
            || workers == 0
        {
            return Err(invalid(
                "Transcode settings are outside their supported bounds",
            ));
        }
        // Never size pools from a possibly huge host grant. At the supported
        // dimensions the encoder cannot use more than eight parallel tiles.
        let threads =
            usize::try_from(workers.min(8)).map_err(|_error| invalid("Invalid worker budget"))?;
        let job = Self {
            call,
            settings,
            threads,
        };
        job.check()?;
        call.progress("Inspecting media", None);
        Ok(job)
    }

    pub fn check(&self) -> Result<()> {
        if self.call.remaining().is_zero() {
            return Err(CallError::new(
                code::TIMED_OUT,
                "Media job reached its deadline",
            ));
        }
        self.call.check_cancelled()
    }

    pub fn max_us(&self) -> i64 {
        i64::from(self.settings.duration_seconds) * 1_000_000
    }

    pub const fn max_samples(&self, rate: u32) -> u32 {
        // The highest accepted rate is 48 kHz and the longest grant is one hour.
        self.settings.duration_seconds * rate
    }
}

pub struct Progress {
    stage: &'static str,
    last: Option<Instant>,
}

impl Progress {
    pub const fn new(stage: &'static str) -> Self {
        Self { stage, last: None }
    }

    pub fn report(&mut self, job: &Job<'_>, done: u32, total: Option<u32>) -> Result<()> {
        job.check()?;
        if self
            .last
            .is_none_or(|time| time.elapsed() >= Duration::from_millis(100))
        {
            let fraction = total
                .filter(|&n| done < n)
                .map(|n| f64::from(done) / f64::from(n));
            job.call.progress(self.stage, fraction);
            self.last = Some(Instant::now());
        }
        Ok(())
    }
}
