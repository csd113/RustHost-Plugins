//! Drive the shipped executable with the same messages as the engine. Each
//! call gets a new process, so everything found later was read from disk.

use std::{
    collections::BTreeMap,
    error::Error,
    io::Write as _,
    path::Path,
    process::{Command, Stdio},
};

use rusthost_plugin::{
    framing,
    protocol::{
        Caller, Hello, HostCall, HostMessage, Identity, PROTOCOL, PluginMessage, Reply, Shutdown,
    },
};
use serde_json::{Map, Value, json};
use tempfile::TempDir;

pub type Test<T = ()> = Result<T, Box<dyn Error>>;

pub struct Host {
    state: TempDir,
    settings: Map<String, Value>,
}

impl Host {
    pub fn new() -> Test<Self> {
        let schema: Value = serde_json::from_str(include_str!("../../schemas/settings.json"))?;
        let rules = schema
            .get("properties")
            .and_then(Value::as_object)
            .ok_or("settings")?;
        let mut settings = Map::new();
        for (name, rule) in rules {
            settings.insert(name.clone(), rule.get("default").ok_or("default")?.clone());
        }
        Ok(Self {
            state: tempfile::tempdir()?,
            settings,
        })
    }

    pub fn set(&mut self, name: &str, value: u64) {
        self.settings.insert(name.to_owned(), json!(value));
    }

    pub fn state(&self) -> &Path {
        self.state.path()
    }

    pub const fn app<'a>(&'a self, id: &'a str) -> User<'a> {
        User {
            host: self,
            kind: "app",
            id: Some(id),
        }
    }

    pub const fn operator(&self) -> User<'_> {
        User {
            host: self,
            kind: "operator",
            id: None,
        }
    }
}

pub struct User<'a> {
    host: &'a Host,
    kind: &'a str,
    id: Option<&'a str>,
}

impl User<'_> {
    pub fn call(&self, operation: &str, args: Value, timeout_ms: u64) -> Test<Reply> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rusthost-search"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().ok_or("stdin")?;
        let mut output = child.stdout.take().ok_or("stdout")?;
        let hello = Hello {
            protocols: vec![PROTOCOL],
            plugin: Identity {
                id: env!("CARGO_PKG_NAME").into(),
                version: env!("CARGO_PKG_VERSION").parse()?,
            },
            state_dir: self.host.state().to_str().ok_or("state path")?.into(),
            settings: self.host.settings.clone(),
            limits: Map::from_iter([("worker_threads".into(), json!(1))]),
            secrets: BTreeMap::new(),
            streams: None,
        };
        let call = HostCall {
            id: 1,
            operation: format!("rusthost-search.{operation}"),
            caller: Caller {
                kind: self.kind.into(),
                id: self.id.map(Into::into),
            },
            args,
            timeout_ms,
            job: None,
        };
        for message in [HostMessage::Hello(hello), HostMessage::Call(call)] {
            input.write_all(&framing::encode(&message)?)?;
        }
        let reply = loop {
            match framing::read(&mut output)?.ok_or("no reply")? {
                PluginMessage::Reply(reply) => break reply,
                PluginMessage::Progress(progress) => {
                    assert!(progress.fraction.is_none_or(|part| part <= 1.0));
                }
                _ => {}
            }
        };
        let stop = HostMessage::Shutdown(Shutdown { timeout_ms: 2000 });
        input.write_all(&framing::encode(&stop)?)?;
        assert!(child.wait()?.success());
        Ok(reply)
    }

    pub fn ok(&self, operation: &str, args: Value) -> Test<Value> {
        let reply = self.call(operation, args, 30_000)?;
        reply
            .result
            .ok_or_else(|| format!("{operation} failed: {:?}", reply.error).into())
    }

    pub fn refused(&self, operation: &str, args: Value, code: &str) -> Test {
        let error = self.call(operation, args, 30_000)?.error;
        assert_eq!(error.map(|error| error.code).as_deref(), Some(code));
        Ok(())
    }

    /// Search the index `wiki` and return the total and the ids of the page.
    pub fn find(&self, query: &str, access: &[&str], more: Value) -> Test<(u64, Vec<String>)> {
        let mut args = json!({"index": "wiki", "query": query, "access": access});
        if let (Some(args), Value::Object(more)) = (args.as_object_mut(), more) {
            args.extend(more);
        }
        let found = self.ok("search", args)?;
        let hits = found.get("hits").and_then(Value::as_array).ok_or("hits")?;
        let ids = hits
            .iter()
            .filter_map(|hit| hit.get("id")?.as_str().map(ToOwned::to_owned))
            .collect();
        let total = found.get("total").and_then(Value::as_u64).ok_or("total")?;
        Ok((total, ids))
    }
}
