//! The host owns three private, per-call directories. Inputs can be read-only
//! hard links into app storage. Only a file created by this call is removed.

use std::{
    fs::{self, File},
    io::{self, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

use crate::job::{Job, Result, invalid, limit, read_error, write_error};

fn directory(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        || !path
            .symlink_metadata()
            .map_err(|e| read_error(&e))?
            .is_dir()
    {
        return Err(invalid("Expected a private job directory"));
    }
    Ok(())
}

pub fn source(job: &Job<'_>) -> Result<File> {
    let root = job.call.job_dir()?;
    directory(root)?;
    let folder = root.join("in");
    directory(&folder)?;
    let inputs = job.call.inputs("source");
    let [input] = inputs.as_slice() else {
        return Err(invalid("Supply exactly one source file"));
    };
    // Accept only a direct child. Check the link itself before opening the
    // file, then use this descriptor throughout, including any second pass.
    if input.path.parent() != Some(&folder)
        || input
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .is_none_or(|s| s.contains([':', '\\']))
        || !input
            .path
            .symlink_metadata()
            .map_err(|e| read_error(&e))?
            .is_file()
    {
        return Err(invalid(
            "Source must be a regular file in the job input folder",
        ));
    }
    let file = File::open(&input.path).map_err(|e| read_error(&e))?;
    let info = file.metadata().map_err(|e| read_error(&e))?;
    if !info.is_file() || info.len() != input.size || info.len() == 0 {
        return Err(invalid("Source length does not match the job"));
    }
    if info.len() > u64::from(job.settings.input_mib) * 1024 * 1024 {
        return Err(limit("Source exceeds max_input_mib"));
    }
    Ok(file)
}

struct Pending {
    path: PathBuf,
    active: bool,
}

impl Drop for Pending {
    fn drop(&mut self) {
        // On a disconnected host even the parent may already be gone.
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub struct Output {
    file: File,
    staged: Pending,
    destination: PathBuf,
    budget: u64,
}

impl Output {
    pub fn create(job: &Job<'_>, name: &'static str, mime: &'static str) -> Result<Self> {
        let work = job.call.work_dir()?;
        directory(&work)?;
        directory(&job.call.job_dir()?.join("out"))?;
        let destination = job.call.output("media", name, mime)?;
        job.check()?;
        // The host gives each job an exclusive work folder. Never open an
        // existing file here, even after a previously interrupted call.
        let path = work.join("media.part");
        let file = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|e| write_error(&e))?;
        Ok(Self {
            file,
            staged: Pending { path, active: true },
            destination,
            budget: job.call.max_output_bytes(),
        })
    }

    pub fn writer(&self) -> Result<Box<dyn oxideav_core::WriteSeek>> {
        Ok(Box::new(BoundedWriter {
            file: self.file.try_clone().map_err(|e| write_error(&e))?,
            position: 0,
            budget: self.budget,
        }))
    }

    pub const fn file(&mut self) -> &mut File {
        &mut self.file
    }

    pub fn publish(mut self, job: &Job<'_>) -> Result<()> {
        self.file.sync_all().map_err(|e| write_error(&e))?;
        drop(self.file);
        job.check()?;
        // A no-replace link makes the complete file visible in one step. A
        // cross-device or unsupported filesystem fails closed. The caller
        // cannot receive anything until the successful SDK reply.
        fs::hard_link(&self.staged.path, &self.destination).map_err(|e| write_error(&e))?;
        let mut published = Pending {
            path: self.destination,
            active: true,
        };
        fs::remove_file(&self.staged.path).map_err(|e| write_error(&e))?;
        self.staged.active = false;
        job.check()?;
        published.active = false;
        Ok(())
    }
}

// Charge the furthest byte, including sparse seeks. Rewrites to container
// headers do not consume the same space twice.
struct BoundedWriter {
    file: File,
    position: u64,
    budget: u64,
}

impl Write for BoundedWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let length = u64::try_from(bytes.len()).map_err(io::Error::other)?;
        if length > self.budget.saturating_sub(self.position) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let written = self.file.write(bytes)?;
        self.position += u64::try_from(written).map_err(io::Error::other)?;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

impl Seek for BoundedWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.position = self.file.seek(pos)?;
        if self.position > self.budget {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(self.position)
    }
}
