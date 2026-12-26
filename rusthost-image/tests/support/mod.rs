//! Drive the shipped executable with the same frame types as the engine.
//! Each call gets a fresh job tree. Check cleanup on every path.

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
        Caller, Hello, HostCall, HostMessage, Identity, Job, JobInput, PROTOCOL, PluginMessage,
        Reply, Shutdown,
    },
};
use serde_json::{Map, Value, json};

pub type Test<T = ()> = Result<T, Box<dyn Error>>;

fn hello(dir: String, overrides: Value) -> Test<Hello> {
    let schema: Value = serde_json::from_str(include_str!("../../schemas/settings.json"))?;
    let mut settings = Map::new();
    for (key, rule) in schema
        .get("properties")
        .and_then(Value::as_object)
        .ok_or("settings")?
    {
        settings.insert(
            key.clone(),
            rule.get("default").ok_or("missing default")?.clone(),
        );
    }
    let Value::Object(overrides) = overrides else {
        return Err("settings must be an object".into());
    };
    settings.extend(overrides);
    Ok(Hello {
        protocols: vec![PROTOCOL],
        plugin: Identity {
            id: env!("CARGO_PKG_NAME").into(),
            version: env!("CARGO_PKG_VERSION").parse()?,
        },
        state_dir: dir,
        settings,
        limits: Map::from_iter([("worker_threads".into(), json!(1))]),
        secrets: BTreeMap::new(),
        streams: None,
    })
}

fn exchange(greeting: Hello, call: HostCall) -> Test<Reply> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rusthost-image"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().ok_or("stdin")?;
    let mut output = child.stdout.take().ok_or("stdout")?;
    let identity = greeting.plugin.clone();
    input.write_all(&framing::encode(&HostMessage::Hello(greeting))?)?;
    let Some(PluginMessage::Ready(ready)) = framing::read(&mut output)? else {
        return Err("not ready".into());
    };
    assert_eq!(ready.plugin, identity);
    assert_eq!(ready.protocol, PROTOCOL);
    input.write_all(&framing::encode(&HostMessage::Call(call))?)?;
    let reply = loop {
        match framing::read(&mut output)? {
            Some(PluginMessage::Progress(p)) => {
                assert_eq!(p.call, 1);
                assert!(p.fraction.is_none_or(|f| (0.0..=1.0).contains(&f)));
            }
            Some(PluginMessage::Reply(r)) => break r,
            _ => return Err("missing job reply".into()),
        }
    };
    input.write_all(&framing::encode(&HostMessage::Shutdown(Shutdown {
        timeout_ms: 2000,
    }))?)?;
    assert!(child.wait()?.success());
    assert_eq!(reply.call, 1);
    Ok(reply)
}

pub struct Answer {
    pub reply: Reply,
    pub file: Vec<u8>,
}

impl Answer {
    pub fn result(&self) -> Test<&Value> {
        self.reply
            .result
            .as_ref()
            .ok_or_else(|| format!("no result: {:?}", self.reply.error).into())
    }

    pub fn refused(&self, code: &str) {
        assert_eq!(
            self.reply.error.as_ref().map(|e| e.code.as_str()),
            Some(code)
        );
        assert!(self.reply.result.is_none());
    }
}

pub fn invoke(
    source: &[u8],
    op: &str,
    args: Value,
    settings: Value,
    collision: bool,
) -> Test<Answer> {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    for name in ["in", "out", "work", "state"] {
        fs::create_dir(root.join(name))?;
    }
    fs::write(root.join("in/1"), source)?;
    let dest = root.join("out/image.webp");
    if collision {
        fs::write(&dest, b"prior output")?;
    }
    let call = HostCall {
        id: 1,
        operation: format!("rusthost-image.{op}"),
        args,
        caller: Caller {
            kind: "operator".into(),
            id: None,
        },
        timeout_ms: 30_000,
        job: Some(Job {
            id: "j_1".into(),
            dir: root.to_str().ok_or("job path")?.into(),
            max_output_bytes: 128 << 20,
            inputs: vec![JobInput {
                slot: "source".into(),
                path: "in/1".into(),
                media: "application/octet-stream".into(),
                size: source.len().try_into()?,
            }],
        }),
    };
    let greeting = hello(
        root.join("state").to_str().ok_or("state path")?.into(),
        settings,
    )?;
    let reply = exchange(greeting, call)?;
    assert_eq!(fs::read(root.join("in/1"))?, source);
    assert_eq!(fs::read_dir(root.join("work"))?.count(), 0);
    if collision {
        assert_eq!(fs::read(dest)?, b"prior output");
    }
    let file = if reply.error.is_some() || op == "inspect" {
        assert_eq!(reply.outputs, []);
        Vec::new()
    } else {
        let [output] = reply.outputs.as_slice() else {
            return Err("missing output".into());
        };
        assert_eq!(output.slot, "image");
        let name = match output.media.as_str() {
            "image/webp" => "out/image.webp",
            "image/jpeg" => "out/image.jpg",
            "image/png" => "out/image.png",
            _ => return Err("unexpected output type".into()),
        };
        assert_eq!(output.path, name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            assert_eq!(
                fs::metadata(root.join(name))?.permissions().mode() & 0o777,
                0o600
            );
        }
        let bytes = fs::read(root.join(name))?;
        assert_eq!(
            reply.result.as_ref().and_then(|v| v.get("bytes")),
            Some(&json!(bytes.len()))
        );
        bytes
    };
    assert_eq!(
        fs::read_dir(root.join("out"))?.count(),
        reply.outputs.len() + usize::from(collision)
    );
    Ok(Answer { reply, file })
}

pub fn convert(input: &[u8], args: Value) -> Test<Answer> {
    invoke(input, "convert", args, json!({}), false)
}
