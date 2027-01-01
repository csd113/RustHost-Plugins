//! A synthetic data folder, and the shipped program driven with the same
//! messages as `RustHost` sends.

use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use rusthost_plugin::{
    framing,
    protocol::{
        BackupContext, BackupHello, BackupReady, CallError, Caller, Cancel, Hello, HostCall,
        HostMessage, Identity, Job, PROTOCOL, PluginMessage, Shutdown,
    },
};
use serde_json::{Map, Value, json};

pub type Test<T = ()> = Result<T, Box<dyn Error>>;

pub struct Data {
    temp: tempfile::TempDir,
    pub settings: PathBuf,
    pub site: PathBuf,
    pub stopped: bool,
    pub coordinated: bool,
}

impl Data {
    /// An installation with this plugin and a static page.
    pub fn new() -> Test<Self> {
        let temp = tempfile::tempdir()?;
        let data = Self {
            settings: temp.path().join("settings.toml"),
            site: temp.path().join("site"),
            temp,
            stopped: true,
            coordinated: true,
        };
        fs::create_dir_all(data.path("plugins/rusthost-backup/state"))?;
        data.write("settings.toml", "[site]\ndirectory = \"site\"\n")?;
        data.write("site/index.html", "original")?;
        data.write("runtime/backup.lock", "")?;
        data.write("runtime/instance.lock", "")?;
        Ok(data)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.temp.path().join(name)
    }

    pub fn write(&self, name: &str, content: impl AsRef<[u8]>) -> Test {
        let path = self.path(name);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        Ok(fs::write(path, content)?)
    }

    pub fn read(&self, name: &str) -> Test<String> {
        Ok(fs::read_to_string(self.path(name)).map_err(|error| format!("{name}: {error}"))?)
    }

    pub fn call(&self, operation: &str, args: Value) -> Test<Result<Value, CallError>> {
        self.run(operation, args, "", None)
    }

    pub fn call_to(
        &self,
        destination: &Path,
        operation: &str,
        args: Value,
    ) -> Test<Result<Value, CallError>> {
        let destination = destination.to_str().ok_or("destination")?;
        self.run(operation, args, destination, None)
    }

    /// Cancel the job as soon as it reports a stage.
    pub fn cancel_at(
        &self,
        stage: &str,
        operation: &str,
        args: Value,
    ) -> Test<Result<Value, CallError>> {
        self.run(operation, args, "", Some(stage))
    }

    pub fn create(&self, args: Value) -> Test<String> {
        let created = self.call("create", args)??;
        Ok(text(&created, "archive")?.to_owned())
    }

    /// Preview, then restore with the confirmation.
    pub fn restore(&self, archive: &str) -> Test<Value> {
        let preview = self.call("preview", json!({ "archive": archive }))??;
        let confirm = text(&preview, "confirmation")?;
        Ok(self.call("restore", json!({ "archive": archive, "confirm": confirm }))??)
    }

    fn run(
        &self,
        operation: &str,
        args: Value,
        destination: &str,
        cancel_at: Option<&str>,
    ) -> Test<Result<Value, CallError>> {
        // As the command line does during a call to a stopped instance.
        let host = fs::File::open(self.path("runtime/instance.lock"))?;
        // Waits, because a program that another test starts at the same moment
        // can hold the lock of an earlier call until it runs.
        host.lock()?;
        let job = tempfile::tempdir()?;
        fs::create_dir(job.path().join("work"))?;
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusthost-backup"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let mut input = child.stdin.take().ok_or("stdin")?;
        let mut output = child.stdout.take().ok_or("stdout")?;
        let state = self.path("plugins/rusthost-backup/state");
        let message = HostMessage::Hello(Hello {
            protocols: vec![PROTOCOL],
            plugin: Identity {
                id: env!("CARGO_PKG_NAME").into(),
                version: env!("CARGO_PKG_VERSION").parse()?,
            },
            state_dir: state.to_str().ok_or("state")?.into(),
            settings: Map::from_iter([("destination".into(), json!(destination))]),
            limits: Map::from_iter([("worker_threads".into(), json!(1))]),
            secrets: BTreeMap::new(),
            streams: None,
        });
        let backup = self.coordinated.then(|| BackupContext {
            data_dir: self.path(""),
            settings_path: self.settings.clone(),
            site_root: self.site.clone(),
            stopped: self.stopped,
            engine_version: "0.1.0".into(),
        });
        input.write_all(&framing::encode(&BackupHello { message, backup })?)?;
        let Some(BackupReady {
            message: PluginMessage::Ready(_),
            backup_locked,
        }) = framing::read(&mut output)?
        else {
            return Err("not ready".into());
        };
        assert_eq!(backup_locked, self.coordinated);
        if backup_locked {
            let lock = fs::File::open(self.path("runtime/backup.lock"))?;
            assert!(matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)));
        }
        let mut send =
            |message: &HostMessage| -> Test { Ok(input.write_all(&framing::encode(message)?)?) };
        send(&HostMessage::Call(HostCall {
            id: 1,
            operation: format!("rusthost-backup.{operation}"),
            args,
            caller: Caller {
                kind: "operator".into(),
                id: None,
            },
            timeout_ms: 60_000,
            job: Some(Job {
                id: "j_1".into(),
                dir: job.path().to_str().ok_or("job")?.into(),
                max_output_bytes: 1 << 20,
                inputs: Vec::new(),
            }),
        }))?;
        let reply = loop {
            match framing::read(&mut output)? {
                Some(PluginMessage::Progress(progress)) => {
                    if cancel_at == Some(progress.stage.as_str()) {
                        send(&HostMessage::Cancel(Cancel { call: 1 }))?;
                    }
                }
                Some(PluginMessage::Reply(reply)) => break reply,
                _ => return Err("no reply".into()),
            }
        };
        send(&HostMessage::Shutdown(Shutdown { timeout_ms: 2000 }))?;
        assert!(child.wait()?.success());
        Ok(match reply.error {
            Some(error) => Err(error),
            None => Ok(reply.result.unwrap_or_default()),
        })
    }
}

pub fn text<'a>(value: &'a Value, key: &str) -> Test<&'a str> {
    let found = value.get(key).and_then(Value::as_str);
    Ok(found.ok_or_else(|| format!("{key} is missing in {value}"))?)
}

/// The error code of a call that must not succeed.
pub fn refused(outcome: Test<Result<Value, CallError>>) -> Test<String> {
    match outcome? {
        Ok(result) => Err(format!("this should have failed: {result}").into()),
        Err(error) => Ok(error.code),
    }
}
