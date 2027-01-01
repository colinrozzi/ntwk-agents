//! Files of yours, through Theater's filesystem handler. Its root is your home, and a path is from there. What of it may
//! be read and written is in manifest.toml.
//!
//! Theater keeps all that's read in the runner's chain, so nothing secret is read here. And it waits for whoever
//! writes to a pipe, so neither is anything that an agent can write.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use packr_guest::{import, Value};

use crate::{bytes, field, items, text};

#[import(module = "theater:simple/filesystem", name = "read-file")]
fn fs_read(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "exists")]
fn fs_exists(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "list-dir")]
fn fs_list(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "create-dir")]
fn fs_create_dir(path: String) -> Value;
#[import(module = "theater:simple/filesystem", name = "write-file")]
fn fs_write(path: String, content: Vec<u8>) -> Value;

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

pub fn read(path: &str) -> Result<Vec<u8>, String> {
    said(path, fs_read(path.to_string())).map(|v| bytes(Some(&v)))
}

pub fn is_there(path: &str) -> Result<bool, String> {
    said(path, fs_exists(path.to_string())).map(|v| matches!(v, Value::Bool(true)))
}

/// What's in a folder, and whether that's a folder; nothing, if it isn't there
pub fn list(path: &str) -> Vec<(String, bool)> {
    let Ok(v) = said(path, fs_list(path.to_string())) else { return Vec::new() };
    items(&v).iter().map(|e| (text(field(e, "name")), matches!(field(e, "is-dir"), Some(Value::Bool(true))))).collect()
}

/// A folder, and the ones it's in
pub fn make_dir(path: &str) -> Result<(), String> {
    said(path, fs_create_dir(path.to_string())).map(|_| ())
}

/// An empty file, if nothing is there
pub fn touch(path: &str) -> Result<(), String> {
    if is_there(path)? {
        return Ok(());
    }
    said(path, fs_write(path.to_string(), Vec::new())).map(|_| ())
}
