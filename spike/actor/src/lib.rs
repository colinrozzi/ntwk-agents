//! Spike: an actor that runs an agent as a process and talks to it by lines.
//! Generic over the program: what the lines mean (Claude's stream-json) is the caller's.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, GraphValue, Value, ValueType};
use theater_guest::State;

packr_guest::setup_guest!();

pack_types! {
    record spawn-spec {
        program: string,
        args: list<string>,
        cwd: option<string>,
        env: list<tuple<string, string>>,
        clear-env: bool,
        pty: option<tuple<u16, u16>>,
        stdin: string,
        stdout: string,
        stderr: string,
    }

    record process-status {
        running: bool,
        exit-code: option<s32>,
        signal: option<s32>,
    }

    imports {
        theater:simple/self {
            log: func(msg: string),
        }
        theater:simple/process {
            spawn: func(spec: spawn-spec) -> result<string, string>,
            write-stdin: func(process-id: string, data: list<u8>) -> result<u64, string>,
            close-stdin: func(process-id: string) -> result<_, string>,
            set-active: func(process-id: string, mode: string) -> result<_, string>,
        }
    }
    exports {
        theater:simple/actor.init: func(config: value) -> result<_, string>,
        theater:simple/actor.get-state: func() -> value,
        theater:simple/process-client.on-output: func(process-id: string, stream: string, data: list<u8>) -> result<_, string>,
        theater:simple/process-client.on-exit: func(process-id: string, status: process-status) -> result<_, string>,
        theater:simple/process-client.handle-process-transfer: func(process-id: string) -> result<_, string>,
        spike:agent/agent.start: func(program: string, args: list<string>, cwd: string) -> result<string, string>,
        spike:agent/agent.send: func(line: string) -> result<_, string>,
        spike:agent/agent.finish: func() -> result<_, string>,
        spike:agent/agent.lines: func(from: u32) -> result<list<string>, string>,
        spike:agent/agent.ended: func() -> result<string, string>,
    }
}

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/process", name = "spawn")]
fn p_spawn(spec: Value) -> Value;
#[import(module = "theater:simple/process", name = "write-stdin")]
fn p_write(process_id: String, data: Vec<u8>) -> Value;
#[import(module = "theater:simple/process", name = "close-stdin")]
fn p_close_stdin(process_id: String) -> Value;
#[import(module = "theater:simple/process", name = "set-active")]
fn p_set_active(process_id: String, mode: String) -> Value;

#[derive(Clone, GraphValue, State)]
struct Agent {
    pid: String,
    /// stdout, split into lines
    lines: Vec<String>,
    partial: Vec<u8>,
    stderr: String,
    /// "" while running; then how it ended
    ended: String,
}

fn ok(v: Value) -> Value {
    Value::Result { ok_type: v.infer_type(), err_type: ValueType::String, value: Ok(Box::new(v)) }
}
fn ok_unit() -> Value {
    ok(Value::Tuple(vec![]))
}
fn answer(r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => ok(v),
        Err(e) => Value::Result { ok_type: ValueType::String, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}
fn unwrap(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(i), .. } => Ok(*i),
        Value::Result { value: Err(i), .. } => Err(format!("{:?}", i)),
        other => Err(format!("expected a result: {:?}", other)),
    }
}
fn s(x: &str) -> Value {
    Value::String(String::from(x))
}
fn none(t: ValueType) -> Value {
    Value::Option { inner_type: t, value: None }
}

fn pid() -> Result<String, String> {
    let p = Agent::with(|a| a.pid.clone());
    if p.is_empty() { Err(String::from("not started")) } else { Ok(p) }
}

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    Agent::set(Agent { pid: String::new(), lines: Vec::new(), partial: Vec::new(), stderr: String::new(), ended: String::new() });
    ok_unit()
}

#[export(name = "spike:agent/agent.start")]
fn start(program: String, args: Vec<String>, cwd: String) -> Value {
    answer((|| {
        let spec = Value::Record {
            type_name: String::from("spawn-spec"),
            fields: vec![
                (String::from("program"), Value::String(program)),
                (String::from("args"), Value::List { elem_type: ValueType::String, items: args.into_iter().map(Value::String).collect() }),
                (String::from("cwd"), Value::Option { inner_type: ValueType::String, value: Some(Box::new(Value::String(cwd))) }),
                (String::from("env"), Value::List { elem_type: ValueType::Tuple(vec![ValueType::String, ValueType::String]), items: Vec::new() }),
                (String::from("clear-env"), Value::Bool(false)),
                (String::from("pty"), none(ValueType::Tuple(vec![ValueType::U16, ValueType::U16]))),
                (String::from("stdin"), s("")),
                (String::from("stdout"), s("")),
                (String::from("stderr"), s("")),
            ],
        };
        let pid = match unwrap(p_spawn(spec))? {
            Value::String(p) => p,
            other => return Err(format!("spawn: {:?}", other)),
        };
        Agent::with_mut(|a| a.pid = pid.clone());
        unwrap(p_set_active(pid.clone(), String::from("active")))?;
        log(format!("agent-spike: started {}", pid));
        Ok(Value::String(pid))
    })())
}

#[export(name = "spike:agent/agent.send")]
fn send(line: String) -> Value {
    answer((|| {
        let mut b = line.into_bytes();
        b.push(b'\n');
        unwrap(p_write(pid()?, b))?;
        Ok(Value::Tuple(vec![]))
    })())
}

#[export(name = "spike:agent/agent.finish")]
fn finish() -> Value {
    answer((|| {
        unwrap(p_close_stdin(pid()?))?;
        Ok(Value::Tuple(vec![]))
    })())
}

#[export(name = "spike:agent/agent.lines")]
fn lines(from: u32) -> Value {
    let items = Agent::with(|a| a.lines.iter().skip(from as usize).cloned().map(Value::String).collect());
    ok(Value::List { elem_type: ValueType::String, items })
}

#[export(name = "spike:agent/agent.ended")]
fn ended() -> Value {
    ok(Value::String(Agent::with(|a| a.ended.clone())))
}

#[export(name = "theater:simple/process-client.on-output")]
fn on_output(_process_id: String, stream: String, data: Vec<u8>) -> Value {
    Agent::with_mut(|a| {
        if stream == "stderr" {
            a.stderr.push_str(&String::from_utf8_lossy(&data));
            return;
        }
        a.partial.extend_from_slice(&data);
        while let Some(i) = a.partial.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = a.partial.drain(..=i).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            if !line.is_empty() {
                a.lines.push(line);
            }
        }
    });
    ok_unit()
}

#[export(name = "theater:simple/process-client.on-exit")]
fn on_exit(_process_id: String, status: Value) -> Value {
    Agent::with_mut(|a| {
        let tail: String = a.stderr.chars().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect();
        a.ended = format!("{:?} stderr: {}", status, tail);
    });
    ok_unit()
}

#[export(name = "theater:simple/process-client.handle-process-transfer")]
fn handle_process_transfer(_process_id: String) -> Value {
    ok_unit()
}
