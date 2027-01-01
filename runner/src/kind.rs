//! A kind of agent: a folder on this machine, `<kinds>/<name>/` (`~/.config/ntwk-agents/kinds`, as
//! `ntwk-agents runner` has it), with
//!
//! - `kind.toml`, its defaults: `container` (true or false), `model` and `reads` (folders). Each may be
//!   left out, and so may the file
//! - `brief.md`, what an agent of this kind is told before anything else
//!
//! The folder of kinds is the runner's filesystem grant, to read only. What an agent's start says itself
//! goes before what its kind does.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::Value;
use sha2::{Digest, Sha256};
use toml::{Table, Value as Toml};

use crate::{bytes, call, field, fs_exists, fs_read, s, text, STATE};

/// What a kind.toml says
#[derive(Default)]
struct Defaults {
    container: bool,
    model: String,
    reads: Vec<String>,
}

fn defaults(toml: &str) -> Result<Defaults, String> {
    let table: Table = toml.parse().map_err(|e: toml::de::Error| e.to_string().split_whitespace().collect::<Vec<_>>().join(" "))?;
    let mut d = Defaults::default();
    for (name, v) in table {
        match (name.as_str(), v) {
            ("container", Toml::Boolean(b)) => d.container = b,
            ("model", Toml::String(m)) => d.model = m,
            ("reads", Toml::Array(dirs)) => {
                for dir in dirs {
                    d.reads.push(dir.as_str().ok_or("reads is a list of folders")?.to_string());
                }
            }
            ("container", _) => return Err("container is true or false".to_string()),
            ("model", _) => return Err("model is a string".to_string()),
            ("reads", _) => return Err("reads is a list of folders".to_string()),
            // one that was misspelled would go unnoticed
            _ => return Err(format!("there's no {name}: container, model and reads")),
        }
    }
    Ok(d)
}

/// What a filesystem call said, or why it couldn't
fn said(path: &str, answer: Value) -> Result<Value, String> {
    match answer {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::Variant { payload, .. } if !payload.is_empty() => text(payload.first()),
            other => format!("{path}: {other:?}"),
        }),
        other => Err(format!("{path}: {other:?}")),
    }
}

/// A file of the kinds', from their folder
fn read(path: &str) -> Result<Vec<u8>, String> {
    said(path, fs_read(path.to_string())).map(|v| bytes(Some(&v)))
}

fn is_there(path: &str) -> Result<bool, String> {
    said(path, fs_exists(path.to_string())).map(|v| matches!(v, Value::Bool(true)))
}

/// Read an agent's kind, and publish what it gets of it: its brief, and what holds for it
pub fn brief(a: &Value, id: &str) -> Result<(), String> {
    let kind = text(field(a, "kind"));
    // it's from an event, and a path is made of it
    if !kind.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("a kind is a folder's name, not {kind}"));
    }
    let kinds = STATE.with(|st| st.kinds.clone());
    if kinds.is_empty() {
        return Err(format!("no kind {kind}: its runner wasn't told where its kinds are"));
    }
    if !is_there(&kind)? {
        return Err(format!("no kind {kind}: there's no {kinds}/{kind} on its runner"));
    }
    let wrong = |e: String| format!("in {kinds}: {e}");
    let toml = format!("{kind}/kind.toml");
    let d = if is_there(&toml).map_err(wrong)? {
        let says = String::from_utf8(read(&toml).map_err(wrong)?).map_err(|_| wrong(format!("{toml}: it isn't text")))?;
        defaults(&says).map_err(|e| wrong(format!("{toml}: {e}")))?
    } else {
        Defaults::default()
    };
    let file = read(&format!("{kind}/brief.md")).map_err(wrong)?;
    let sum: String = Sha256::digest(&file).iter().map(|b| format!("{b:02x}")).collect();
    let brief = String::from_utf8_lossy(&file);

    let own = |name: &str, kinds: String| Some(text(field(a, name))).filter(|x| !x.is_empty()).unwrap_or(kinds);
    let within = own("within", if d.container { "container" } else { "" }.to_string());
    let contained = within == "container";
    let said: Vec<String> = text(field(a, "reads")).split_whitespace().map(|r| r.to_string()).collect();
    // elsewhere it can read what you can
    let reads = if !contained { Vec::new() } else if said.is_empty() { d.reads } else { said };
    let reads = Value::List { elem_type: packr_guest::ValueType::String, items: reads.into_iter().map(Value::String).collect() };
    call("briefed", [s(id), s(&sum), s(&brief), s(if contained { "container" } else { "" }), reads, s(&own("model", d.model))].into()).map(|_| ()).map_err(|e| format!("its kind {kind}: {e}"))
}
