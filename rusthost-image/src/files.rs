//! The host supplies a private job tree and owns final delivery.

use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use crate::{
    Result,
    api::Output,
    internal, invalid,
    job::{Job, amount, buffer, length, overflow},
    limit, unsupported,
};

const BLOCK: usize = 64 * 1024;

fn directory(path: &Path) -> Result<()> {
    if !path.is_absolute() || !fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Err(internal("private job directory unavailable"));
    }
    Ok(())
}

pub fn read(job: &Job<'_>) -> Result<Vec<u8>> {
    let root = job.call.job_dir()?;
    directory(root)?;
    let dir = root.join("in");
    directory(&dir)?;
    let source = &job.source;
    if source.path.parent() != Some(dir.as_path())
        || !fs::symlink_metadata(&source.path).is_ok_and(|m| m.is_file() && m.len() == source.size)
    {
        return Err(invalid(
            "expected a regular source in the job input directory",
        ));
    }
    let mut file = File::open(&source.path).map_err(|_error| internal("cannot open source"))?;
    let mut bytes = buffer(length(source.size)?)?;
    for block in bytes.chunks_mut(BLOCK) {
        job.check()?;
        file.read_exact(block)
            .map_err(|_error| unsupported("incomplete input"))?;
    }
    if file
        .read(&mut [0])
        .map_err(|_error| internal("cannot read source"))?
        != 0
    {
        return Err(invalid("input size changed"));
    }
    Ok(bytes)
}

fn write_error(_error: std::io::Error) -> rusthost_plugin::protocol::CallError {
    internal("cannot write the private image file")
}

struct WorkFile(Option<PathBuf>);

impl Drop for WorkFile {
    fn drop(&mut self) {
        // The host also reclaims the private tree on disconnect or termination.
        if let Some(path) = self.0.take()
            && fs::remove_file(path).is_err()
        {
            eprintln!("Image could not clean its work file");
        }
    }
}

pub struct Pending {
    // Close before the guard runs, including on Windows.
    file: File,
    work: WorkFile,
    pub written: u64,
}

impl Pending {
    pub fn create(job: &Job<'_>) -> Result<Self> {
        let work = job.call.work_dir()?;
        directory(&work)?;
        directory(&job.call.job_dir()?.join("out"))?;
        let path = work.join("image.part");
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let file = options.open(&path).map_err(write_error)?;
        Ok(Self {
            file,
            work: WorkFile(Some(path)),
            written: 0,
        })
    }

    pub fn remaining(&self, job: &Job<'_>) -> u64 {
        job.max_output().saturating_sub(self.written)
    }

    pub fn append(&mut self, job: &Job<'_>, data: &[u8]) -> Result<()> {
        let end = self
            .written
            .checked_add(amount(data.len())?)
            .ok_or_else(overflow)?;
        if end > job.max_output() {
            return Err(limit("encoded image exceeds the output budget"));
        }
        for block in data.chunks(BLOCK) {
            job.check()?;
            self.file.write_all(block).map_err(write_error)?;
        }
        self.written = end;
        Ok(())
    }

    pub fn patch_header(&mut self, header: &[u8]) -> Result<()> {
        if amount(header.len())? > self.written {
            return Err(internal("invalid animation header"));
        }
        self.file.seek(SeekFrom::Start(0)).map_err(write_error)?;
        self.file.write_all(header).map_err(write_error)
    }

    pub fn publish(mut self, job: &Job<'_>, format: Output) -> Result<u64> {
        job.stage("validating")?;
        self.file.flush().map_err(write_error)?;
        self.file.sync_all().map_err(write_error)?;
        let size = self.file.metadata().map_err(write_error)?.len();
        if size == 0 || size != self.written || size > job.max_output() {
            return Err(internal("incomplete encoded image"));
        }
        drop(self.file);
        job.check()?;
        let (name, media) = format.file();
        let dest = job.call.output("image", name, media)?;
        let path = self
            .work
            .0
            .as_ref()
            .ok_or_else(|| internal("missing work file"))?;
        renamest::rename_exclusive(path, dest)
            .map_err(|_error| internal("cannot publish a new image in this job"))?;
        self.work.0 = None;
        Ok(size)
    }
}
