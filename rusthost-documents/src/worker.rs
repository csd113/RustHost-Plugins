//! One process for each job. It can be stopped at any moment, whatever a
//! decoder is doing, and a crash or too much memory ends only that job.

use std::{
    cell::{Cell, RefCell},
    env,
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    panic,
    path::PathBuf,
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};

use rusthost_plugin::{
    Call,
    protocol::{CallError, code},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::{MEMORY, Result, api::Settings, compose, internal, limit, markdown, pdf, text};

pub const FLAG: &str = "--worker";

const MARKDOWN: &str = "rusthost-documents.markdown";
const PREVIEW: &str = "rusthost-documents.preview";
const EXTRACT: &str = "rusthost-documents.extract-text";
const CREATE: &str = "rusthost-documents.create-pdf";
pub const OPERATIONS: [&str; 4] = [MARKDOWN, PREVIEW, EXTRACT, CREATE];

const POLL: Duration = Duration::from_millis(50);
/// Deeply nested documents need more than the platforms' usual stacks.
const STACK: usize = 32 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
struct Request {
    operation: String,
    args: Value,
    settings: Settings,
    source: Option<Source>,
    out: PathBuf,
    max_output: u64,
}

#[derive(Deserialize, Serialize)]
struct Source {
    path: PathBuf,
    size: u64,
}

#[derive(Deserialize, Serialize)]
enum Message {
    Progress(String, Option<f64>),
    Done(Value, Vec<Output>),
    Failed(CallError),
}

#[derive(Deserialize, Serialize)]
struct Output {
    slot: String,
    name: String,
    media: String,
}

/// Run one job in a new process and pass on what it reports.
pub fn run(call: &Call, operation: &str, args: Value) -> Result<Value> {
    let settings: Settings = call.settings()?;
    let request = Request {
        operation: operation.to_owned(),
        args,
        settings,
        source: call.input("source").ok().map(|input| Source {
            path: input.path,
            size: input.size,
        }),
        out: call.job_dir()?.join("out"),
        max_output: call.max_output_bytes().min(settings.output_bytes),
    };
    let mut line = serde_json::to_vec(&request).map_err(|e| internal("cannot start", &e))?;
    line.push(b'\n');

    let mut worker = Worker::start()?;
    // The worker ends itself once this pipe closes, so it never outlives us.
    let mut input = worker.0.stdin.take();
    if let Some(pipe) = &mut input {
        pipe.write_all(&line)
            .map_err(|e| internal("cannot start the document worker", &e))?;
    }
    let (sender, messages) = mpsc::channel();
    if let Some(output) = worker.0.stdout.take() {
        thread::spawn(move || forward(output, &sender));
    }
    loop {
        match messages.recv_timeout(POLL) {
            Ok(Message::Progress(stage, fraction)) => call.progress(&stage, fraction),
            Ok(Message::Done(result, outputs)) => {
                check(call)?;
                for output in outputs {
                    call.output(&output.slot, &output.name, &output.media)?;
                }
                return Ok(result);
            }
            Ok(Message::Failed(error)) => return Err(error),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                check(call)?;
                return Err(crashed(worker.0.wait()));
            }
        }
        check(call)?;
    }
}

fn check(call: &Call) -> Result<()> {
    if call.remaining().is_zero() {
        return Err(CallError::new(
            code::TIMED_OUT,
            "the document took longer than the job may",
        ));
    }
    call.check_cancelled()
}

fn forward(output: ChildStdout, sender: &Sender<Message>) {
    for line in BufReader::new(output).lines() {
        let message = line.and_then(|line| Ok(serde_json::from_str(&line)?));
        let Ok(message) = message else { return };
        if sender.send(message).is_err() {
            return;
        }
    }
}

/// The allocator and the stack guard abort. A panic has an exit code.
fn crashed(status: io::Result<ExitStatus>) -> CallError {
    match status {
        Ok(status) if status.code() == Some(101) => {
            crate::unsupported("the document could not be processed")
        }
        Ok(_) => limit("the document needs more memory than max_memory_bytes allows"),
        Err(error) => internal("the document worker was lost", &error),
    }
}

struct Worker(Child);

impl Worker {
    fn start() -> Result<Self> {
        let program = env::current_exe().map_err(|e| internal("cannot find the plugin", &e))?;
        Command::new(program)
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map(Self)
            .map_err(|e| internal("cannot start the document worker", &e))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // It may have ended already. Always collect it.
        if self.0.kill().is_err() {
            eprintln!("Documents: a worker could not be stopped");
        }
        if let Err(error) = self.0.wait() {
            eprintln!("Documents: a worker was lost: {error}");
        }
    }
}

fn send(message: &Message) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    let mut output = io::stdout().lock();
    output.write_all(&line)?;
    output.flush()
}

pub fn progress(stage: &str, fraction: Option<f64>) -> Result<()> {
    send(&Message::Progress(stage.to_owned(), fraction))
        .map_err(|e| internal("cannot report progress", &e))
}

/// Progress over things that can be counted.
pub fn step(stage: &str, done: usize, total: usize) -> Result<()> {
    let count = |n| u32::try_from(n).map_or(f64::MAX, f64::from);
    progress(stage, Some(count(done) / count(total.max(1))))
}

/// What the worker process does.
pub fn main() -> io::Result<()> {
    // The usual message can quote the document.
    panic::set_hook(Box::new(|info| {
        eprintln!("Documents: a decoder failed at {:?}", info.location());
    }));
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let request: Request = serde_json::from_str(&line)?;
    thread::spawn(|| {
        // Nothing else is ever sent, so this returns when the plugin is gone.
        let _end = io::stdin().lock().read(&mut [0]);
        std::process::abort();
    });
    let memory = usize::try_from(request.settings.memory_bytes).unwrap_or(usize::MAX);
    if MEMORY.set_limit(memory).is_err() {
        return send(&Message::Failed(limit("max_memory_bytes is too small")));
    }
    let work = thread::Builder::new().stack_size(STACK).spawn(move || {
        let task = Task {
            request,
            written: Cell::new(0),
            outputs: RefCell::default(),
        };
        let message = match task.run() {
            Ok(result) => Message::Done(result, task.outputs.take()),
            Err(error) => Message::Failed(error),
        };
        send(&message)
    })?;
    match work.join() {
        Ok(sent) => sent,
        Err(panic) => panic::resume_unwind(panic),
    }
}

/// The job as the worker sees it.
pub struct Task {
    request: Request,
    written: Cell<u64>,
    outputs: RefCell<Vec<Output>>,
}

impl Task {
    fn run(&self) -> Result<Value> {
        match self.request.operation.as_str() {
            MARKDOWN => self.answer(|_args: Value| markdown::render(self)),
            PREVIEW => self.answer(|args| pdf::preview(self, args)),
            EXTRACT => self.answer(|args| text::extract(self, args)),
            CREATE => self.answer(|args| compose::create(self, args)),
            _ => Err(CallError::new(code::UNKNOWN_OPERATION, "unknown operation")),
        }
    }

    fn answer<A: DeserializeOwned, R: Serialize>(
        &self,
        work: impl FnOnce(A) -> Result<R>,
    ) -> Result<Value> {
        let args = serde_json::from_value(self.request.args.clone())
            .map_err(|error| crate::invalid(error.to_string()))?;
        serde_json::to_value(work(args)?).map_err(|e| internal("cannot report the result", &e))
    }

    pub const fn settings(&self) -> Settings {
        self.request.settings
    }

    /// The input file, which is only ever read.
    pub fn source(&self, most: u64) -> Result<Vec<u8>> {
        let Some(source) = &self.request.source else {
            return Err(crate::invalid("a source file is required"));
        };
        if source.size > most {
            return Err(limit(format!(
                "the document has {} bytes and may have {most}",
                source.size
            )));
        }
        let mut data = Vec::new();
        File::open(&source.path)
            .and_then(|file| file.take(most.saturating_add(1)).read_to_end(&mut data))
            .map_err(|e| internal("the document could not be read", &e))?;
        if u64::try_from(data.len()) != Ok(source.size) {
            return Err(crate::invalid("the document changed while it was read"));
        }
        Ok(data)
    }

    /// Add an output. `RustHost` delivers all of them, or none if the job fails.
    pub fn write(&self, slot: &str, name: &str, media: &str, data: &[u8]) -> Result<()> {
        let size = u64::try_from(data.len()).unwrap_or(u64::MAX);
        let written = self.written.get().saturating_add(size);
        if written > self.request.max_output {
            return Err(limit("the results are larger than the job may write"));
        }
        self.written.set(written);
        let mut options = File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        options
            .open(self.request.out.join(name))
            .and_then(|mut file| file.write_all(data))
            .map_err(|e| internal("a result could not be written", &e))?;
        self.outputs.borrow_mut().push(Output {
            slot: slot.to_owned(),
            name: name.to_owned(),
            media: media.to_owned(),
        });
        Ok(())
    }
}
