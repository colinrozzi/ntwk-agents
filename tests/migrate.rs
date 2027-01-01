//! `migrate`: a store of the old format, signed here as its nodes wrote it, moved on two machines that
//! each have some of the keys.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice::from_ref;
use std::time::Duration;

use ed25519_dalek::{Signer, SigningKey};
use ntwk_agents::migrate::migrate;
use ntwk_agents::{Agent, App, Options, RunnerOptions};
use sha2::{Digest, Sha256};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Who(u8);

impl Who {
    fn signing(&self) -> SigningKey {
        SigningKey::from_bytes(&[self.0; 32])
    }

    fn key(&self) -> String {
        hex(self.signing().verifying_key().as_bytes())
    }
}

/// An old runner's store in a machine's folder, as events are written to it
struct Store(PathBuf);

impl Store {
    fn new(old: &Path) -> Store {
        let node = old.join("runner/node");
        std::fs::create_dir_all(node.join("events")).unwrap();
        Store(node)
    }

    fn write(&self, who: &Who, sm: &str, parents: &[&str], body: &str) -> String {
        let mut text = format!("ntwk 1\nauthor {}\n", who.key());
        if !sm.is_empty() {
            text += &format!("sm {sm}\n");
        }
        parents.iter().for_each(|p| text += &format!("parent {p}\n"));
        text += &format!("body {}\n{body}", body.len());
        let id = hex(&Sha256::digest(&text));
        let file = [who.signing().sign(id.as_bytes()).to_bytes().as_slice(), text.as_bytes()].concat();
        std::fs::write(self.0.join("events").join(&id), file).unwrap();
        let log = std::fs::read_to_string(self.0.join("log")).unwrap_or_default();
        std::fs::write(self.0.join("log"), format!("{log}{id} - - -\n")).unwrap();
        id
    }

    /// Each follows the one before
    fn chain(&self, sm: &str, events: &[(&Who, &str)]) -> String {
        events.iter().fold(sm.to_string(), |last, (who, body)| self.write(who, sm, &[&last], body))
    }
}

/// A machine: its keys, by name, and where it moves to
fn machine(dir: &Path, keys: &[(&str, &Who)]) -> (PathBuf, PathBuf) {
    std::fs::create_dir_all(dir.join("keys")).unwrap();
    for (name, who) in keys {
        std::fs::write(dir.join(format!("keys/{name}.key")), hex(&[who.0; 32])).unwrap();
    }
    (dir.join("home"), dir.join("keys"))
}

fn files(home: &Path) -> BTreeMap<String, Vec<u8>> {
    std::fs::read_dir(home.join("node/events")).unwrap().map(|f| f.unwrap()).map(|f| (f.file_name().into_string().unwrap(), std::fs::read(f.path()).unwrap())).collect()
}

async fn run(m: &(PathBuf, PathBuf), runner: Option<RunnerOptions>) -> App {
    App::run(Options { home: m.0.clone(), keys: m.1.clone(), sync: ntwk_syncer::free_address().unwrap(), runner, peers_dir: None, as_coordinator: false, controller: None }).await.unwrap()
}

async fn until(app: &App, name: &str, want: impl Fn(&Agent) -> bool) -> Agent {
    let mut last = None;
    for _ in 0..200 {
        last = app.agents().await.unwrap().into_iter().find(|a| a.name == name);
        if let Some(a) = last.as_ref().filter(|a| want(a)) {
            return a.clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{name}: last {last:?}");
}

fn agent(name: &str, on: &Who, more: &str) -> String {
    format!("kind agent\nname {name}\nrunner {}\nrun command\n{more}nonce 1\n\nsleep 300", on.key())
}

struct Server(String);

impl Server {
    fn tmux(&self, args: &[&str]) -> bool {
        Command::new("tmux").args(["-L", &self.0]).args(args).output().unwrap().status.success()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let path = Command::new("tmux").args(["-L", &self.0, "display-message", "-p", "#{socket_path}"]).output();
        self.tmux(&["kill-server"]);
        if let Ok(o) = path {
            let _ = std::fs::remove_file(String::from_utf8_lossy(&o.stdout).trim());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn agents_move_with_all_that_counted_and_each_machine_signs_its_own() {
    // me on both machines, whose runners have keys of their own, and my coordinator on the first
    let (me, here, there, coordinator, stranger) = (Who(1), Who(2), Who(3), Who(4), Who(5));
    let dir = tempfile::tempdir().unwrap();
    let old = dir.path().join("old");
    let s = Store::new(&old);
    s.write(&here, "", &[], "kind runner\nname here\n");
    s.write(&there, "", &[], "kind runner\nname there\n");
    let ticket = "cd".repeat(32);

    // one that ended, was cleaned, and wasn't the stranger's to stop; what follows that counts
    let a = s.write(&me, "", &[], &agent("a", &here, &format!("dir \nrepos ~/one ~/two\nbase main\nfor {ticket}\n")));
    s.chain(&a, &[(&here, "kind running\nsession a-1\nworkspace /w/a-1\nbranch agent/a-1\n"), (&stranger, "kind stop\n"), (&here, "kind activity\nis idle\nnote it's in\n"), (&here, "kind ended\nwhy exited 0\n"), (&me, "kind clean\nforce no\n"), (&here, "kind cleaned\nwhy done\n")]);
    // one that's running, by its session's name, which the old id gave it
    let b = s.write(&coordinator, "", &[], &agent("b", &here, "dir /tmp\n"));
    let session = format!("b-{}", &b[..6]);
    s.chain(&b, &[(&here, &format!("kind running\nsession {session}\n"))]);
    // the other machine's, which I stopped from here after what it had said
    let c = s.write(&me, "", &[], &agent("c", &there, "dir /tmp\n"));
    s.chain(&c, &[(&there, "kind running\nsession c-1\n"), (&me, "kind stop\n"), (&there, "kind ended\nwhy stopped\n")]);
    // one of whose events was lost, and one of something else's
    s.write(&here, &a, &[&"ab".repeat(32)], "kind activity\nis working\n");
    s.write(&me, &"ef".repeat(32), &[&"ef".repeat(32)], "kind add\nkey x\n");

    let one = machine(&dir.path().join("one"), &[("ntwk-me", &me), ("ntwk-runner", &here), ("ntwk-coordinator", &coordinator)]);
    let said = migrate(from_ref(&old), &one.0, &one.1, true).await.unwrap();
    assert!(said.contains("nothing was written") && !one.0.exists(), "{said}");
    let said = migrate(from_ref(&old), &one.0, &one.1, false).await.unwrap();
    // the genesis, two runners, the coordinator, three agents, and what counted of them: 5, 1 and 3
    for x in ["read 17 events", "made 16 events", "NOT HERE", &there.key(), "stop ", "didn't count", "isn't here", "wrote 14 events", "runner here, ", "2 agents (1 ended, 1 running)"] {
        assert!(said.contains(x), "{x}: {said}");
    }
    // the other works out the same, and signs the rest
    let two = machine(&dir.path().join("two"), &[("ntwk-me", &me), ("ntwk-runner", &there)]);
    let other = migrate(from_ref(&old), &two.0, &two.1, false).await.unwrap();
    let ids = |s: &str| s.split("ids ").nth(1).unwrap()[..12].to_string();
    assert_eq!(ids(&said), ids(&other));
    let (first, second) = (files(&one.0), files(&two.0));
    assert!(first.iter().all(|(id, f)| second.get(id).is_none_or(|g| f == g)), "each wrote its part of the same");
    assert_eq!(first.keys().chain(second.keys()).collect::<std::collections::BTreeSet<_>>().len(), 16);

    // the runner starts on it: it finds the running one's session, and adds itself with the same event
    let server = Server(format!("ntwk-agents-test-{}-moved", std::process::id()));
    assert!(server.tmux(&["new-session", "-d", "-s", &session, "sleep", "300"]));
    let app = run(&one, Some(RunnerOptions { name: "here".into(), socket: Some(server.0.clone()), ..RunnerOptions::default() })).await;
    let found = until(&app, "b", |a| a.status == "running").await;
    assert_eq!((&found.was, &found.session, &found.author), (&b, &session, &coordinator.key()));
    let first = until(&app, "a", |a| a.clean == "done").await;
    assert_eq!((&first.was, &first.r#for, first.repos.join(" "), first.note.as_str(), first.why.as_str(), first.branch.as_str()), (&a, &ticket, "~/one ~/two".into(), "it's in", "exited 0", "agent/a-1"));
    // what the other machine signed isn't here yet, nor what followed it
    let waits = until(&app, "c", |_| true).await;
    assert_eq!((waits.status.as_str(), waits.session.as_str()), ("starting", ""));
    // and comes from there
    let theirs = run(&two, None).await;
    theirs.add_peer(app.listen()).await.unwrap();
    assert_eq!(until(&app, "c", |a| a.status == "ended").await.why, "stopped");
    until(&theirs, "a", |a| a.clean == "done").await;
    // it's still there after a few looks, and the runner is in the fleet once
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(until(&app, "b", |_| true).await.status, "running");
    assert!(server.tmux(&["has-session", "-t", &format!("={session}")]));
    assert_eq!(app.runners().await.unwrap().len(), 2);

    // it's done once, and from what was signed only
    let again = migrate(from_ref(&old), &two.0, &two.1, false).await.unwrap_err();
    assert!(again.contains("in use") || again.contains("there already"), "{again}");
    let event = s.0.join("events").join(&c);
    let mut file = std::fs::read(&event).unwrap();
    file[3] ^= 1;
    std::fs::write(&event, file).unwrap();
    let e = migrate(&[old], &dir.path().join("three"), &one.1, false).await.unwrap_err();
    assert!(e.contains(&c) && e.contains("isn't signed by its author") && !dir.path().join("three/node").exists(), "{e}");
}
