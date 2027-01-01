//! Drives the shipped program with the messages of the engine. Each call gets
//! a new job folder, and every call checks that its input stays unchanged.

use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    io::Write,
    process::{Command, Stdio},
};

use rusthost_plugin::{
    framing,
    protocol::{
        Caller, Cancel, Hello, HostCall, HostMessage, Identity, Job, JobInput, PROTOCOL,
        PluginMessage, Reply, Shutdown,
    },
};
use serde_json::{Map, Value, json};

pub type Test<T = ()> = Result<T, Box<dyn Error>>;

pub struct Answer {
    pub reply: Reply,
    pub files: Vec<Vec<u8>>,
}

impl Answer {
    pub fn result(&self) -> Test<&Value> {
        self.reply
            .result
            .as_ref()
            .ok_or_else(|| format!("no result: {:?}", self.reply.error).into())
    }

    pub fn file(&self) -> Test<&[u8]> {
        self.result()?;
        Ok(self.files.first().ok_or("no file")?)
    }

    pub fn refused(&self, code: &str) {
        let error = self.reply.error.as_ref();
        assert_eq!(error.map(|e| e.code.as_str()), Some(code), "{error:?}");
        assert_eq!(self.reply.outputs, []);
    }
}

fn hello(state: &str, changes: &Value) -> Test<Hello> {
    let schema: Value = serde_json::from_str(include_str!("../../schemas/settings.json"))?;
    let mut settings = Map::new();
    for (key, rule) in schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or("settings")?
    {
        let value = changes.get(key).or_else(|| rule.get("default"));
        settings.insert(key.clone(), value.ok_or("no default")?.clone());
    }
    Ok(Hello {
        protocols: vec![PROTOCOL],
        plugin: Identity {
            id: env!("CARGO_PKG_NAME").into(),
            version: env!("CARGO_PKG_VERSION").parse()?,
        },
        state_dir: state.into(),
        settings,
        limits: Map::from_iter([("worker_threads".into(), json!(1))]),
        secrets: BTreeMap::new(),
        streams: None,
    })
}

/// Run one job. With `cancel`, cancel it once it reports that stage.
pub fn run(
    operation: &str,
    source: Option<&[u8]>,
    args: Value,
    settings: &Value,
    cancel: Option<&str>,
) -> Test<Answer> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for name in ["in", "out", "work", "state"] {
        fs::create_dir(root.join(name))?;
    }
    let mut inputs = Vec::new();
    if let Some(source) = source {
        fs::write(root.join("in/1"), source)?;
        inputs.push(JobInput {
            slot: "source".into(),
            path: "in/1".into(),
            media: "application/octet-stream".into(),
            size: source.len().try_into()?,
        });
    }
    let call = HostCall {
        id: 1,
        operation: format!("rusthost-documents.{operation}"),
        args,
        caller: Caller {
            kind: "app".into(),
            id: Some("wiki".into()),
        },
        timeout_ms: 60_000,
        job: Some(Job {
            id: "j_1".into(),
            dir: root.to_str().ok_or("path")?.into(),
            max_output_bytes: 128 << 20,
            inputs,
        }),
    };
    let state = root.join("state");
    let hello = hello(state.to_str().ok_or("path")?, settings)?;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rusthost-documents"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("stdin")?;
    let mut output = child.stdout.take().ok_or("stdout")?;
    input.write_all(&framing::encode(&HostMessage::Hello(hello))?)?;
    input.write_all(&framing::encode(&HostMessage::Call(call))?)?;
    let reply = loop {
        match framing::read(&mut output)?.ok_or("the plugin ended")? {
            PluginMessage::Progress(progress) if Some(progress.stage.as_str()) == cancel => {
                input.write_all(&framing::encode(&HostMessage::Cancel(Cancel { call: 1 }))?)?;
            }
            PluginMessage::Reply(reply) => break reply,
            _ => {}
        }
    };
    input.write_all(&framing::encode(&HostMessage::Shutdown(Shutdown {
        timeout_ms: 2000,
    }))?)?;
    assert!(child.wait()?.success());

    if let Some(source) = source {
        assert_eq!(fs::read(root.join("in/1"))?, source);
    }
    let files = reply
        .outputs
        .iter()
        .map(|file| fs::read(root.join(&file.path)))
        .collect::<Result<_, _>>()?;
    Ok(Answer { reply, files })
}

pub fn convert(operation: &str, source: &[u8], args: Value) -> Test<Answer> {
    run(operation, Some(source), args, &json!({}), None)
}
