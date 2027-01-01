//! What counts, whoever wrote it: fleets of events signed here, as a node that doesn't refuse what
//! ntwk-agents does could write them, read by an app on its own.

mod accepts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use accepts::{accepts, nearest, stored, Accepts};
use ed25519_dalek::{Signer, SigningKey};
use ntwk_agents::{Agent, App, Options, Runner};
use ntwk_event::{encode, id_of, to_sign};

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

struct Who(u8);

impl Who {
    fn signing(&self) -> SigningKey {
        SigningKey::from_bytes(&[self.0; 32])
    }

    /// Bare, as an app says it
    fn hex(&self) -> String {
        hex(self.signing().verifying_key().as_bytes())
    }

    /// As events name it
    fn key(&self) -> String {
        format!("ed25519:{}", self.hex())
    }
}

const OWNER: Who = Who(1);

/// The events of the owner's fleet, in the order written: each its id, its line of the log, and its file
struct Store(Vec<(String, String, Vec<u8>)>);

impl Store {
    /// A fleet, by its genesis: answers that's id too
    fn new() -> (Store, String) {
        let mut s = Store(Vec::new());
        let fleet = s.put(&OWNER, None, &[], "kind fleet\n");
        (s, fleet)
    }

    fn put(&mut self, who: &Who, ntwk: Option<&str>, parents: &[&str], body: &str) -> String {
        let mut parents: Vec<String> = parents.iter().map(|p| p.to_string()).collect();
        parents.sort();
        let text = encode(ntwk, &who.key(), &parents, body.as_bytes()).unwrap();
        let id = id_of(&text);
        let file = [who.signing().sign(to_sign(&id).as_bytes()).to_bytes().as_slice(), &text].concat();
        let after = if parents.is_empty() { "-".to_string() } else { parents.join(",") };
        self.0.push((id.clone(), format!("{id} {} {} {after}\n", ntwk.unwrap_or("-"), who.key()), file));
        id
    }

    /// Write an event of the fleet: answers its id
    fn write(&mut self, who: &Who, parents: &[&str], body: &str) -> String {
        let fleet = self.0[0].0.clone();
        self.put(who, Some(&fleet), parents, body)
    }

    async fn run(&self, home: &Path, order: &[usize]) -> App {
        let (node, keys) = (home.join("node"), home.join("keys"));
        std::fs::create_dir_all(node.join("events")).unwrap();
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::write(keys.join("ntwk-me.key"), hex(&[OWNER.0; 32])).unwrap();
        for (id, _, file) in &self.0 {
            std::fs::write(node.join("events").join(id), file).unwrap();
        }
        std::fs::write(node.join("log"), order.iter().map(|i| self.0[*i].1.as_str()).collect::<String>()).unwrap();
        App::run(Options { home: home.into(), keys, sync: ntwk_syncer::free_address().unwrap(), runner: None, peers_dir: None, as_coordinator: false, controller: None }).await.unwrap()
    }

    /// What an app makes of these, once it has read them all: the runners, and the agents by name. It's
    /// the same whatever order they came in, and so is what it writes that it accepts
    async fn read(&self) -> (Vec<Runner>, BTreeMap<String, Agent>) {
        let (runners, agents, _) = self.read_with(None).await;
        (runners, agents)
    }

    /// The same, and what each app wrote. With `node`, all are one node: with the key of this name and file
    async fn read_with(&self, node: Option<(&str, &str)>) -> (Vec<Runner>, BTreeMap<String, Agent>, Vec<Accepts>) {
        let written: Vec<usize> = (0..self.0.len()).collect();
        // every other one first, and those last to first: most come before what they follow
        let mixed = written.iter().rev().filter(|i| *i % 2 == 0).chain(written.iter().filter(|i| *i % 2 == 1)).copied().collect();
        let (mut all, mut wrote) = (Vec::new(), Vec::new());
        for order in [written.clone(), written.into_iter().rev().collect(), mixed] {
            let home = tempfile::tempdir().unwrap();
            if let Some((name, key)) = node {
                for (folder, file, text) in [("keys", format!("{name}.key"), key), ("node", "key".to_string(), name)] {
                    std::fs::create_dir(home.path().join(folder)).unwrap();
                    std::fs::write(home.path().join(folder).join(file), text).unwrap();
                }
            }
            let app = self.run(home.path(), &order).await;
            assert_eq!(app.caught_up().await.unwrap(), None, "it's connected to no one");
            let agents = app.agents().await.unwrap().into_iter().map(|a| (a.name.clone(), a)).collect();
            all.push((app.runners().await.unwrap(), agents));

            let accepts = accepts(home.path(), &self.0[0].0);
            let counted: BTreeSet<&String> = accepts.graph.keys().collect();
            for (event, follows) in &accepts.graph {
                assert_eq!(*follows, nearest(home.path(), event, &counted), "what {event} follows");
            }
            wrote.push(accepts);
        }
        assert!(all.iter().all(|x| format!("{x:?}") == format!("{:?}", all[0])), "whatever order they came in: {all:#?}");
        assert!(wrote.iter().all(|x| x.graph == wrote[0].graph), "and what counts: {wrote:#?}");
        let (runners, agents) = all.pop().unwrap();
        (runners, agents, wrote)
    }
}

fn runner(who: &Who, name: &str) -> String {
    format!("kind add\nrunner {}\nname {name}\n", who.key())
}

fn agent(name: &str, on: &Who) -> String {
    format!("kind agent\nname {name}\nrunner {}\nrun command\ndir /tmp\nnonce 1\n\nsleep 1", on.key())
}

fn on(kind: &str, agent: &str, rest: &str) -> String {
    format!("kind {kind}\nagent {agent}\n{rest}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_owner_adds_and_only_who_was_added_takes_part() {
    let (r, coordinator, stranger) = (Who(2), Who(3), Who(4));
    let (mut s, fleet) = Store::new();
    let has_r = s.write(&OWNER, &[&fleet], &runner(&r, "r"));
    // no one adds themselves, or anyone else; and one with no name isn't added
    let x = s.write(&stranger, &[&has_r], &runner(&stranger, "mine"));
    let x = s.write(&r, &[&x], &format!("kind add\ncoordinator {}\n", r.key()));
    let x = s.write(&OWNER, &[&x], &format!("kind add\nrunner {}\n", stranger.key()));
    // on a runner that wasn't added; with no name; by who wasn't, a runner too
    let x = s.write(&OWNER, &[&x], &agent("nowhere", &stranger));
    let x = s.write(&OWNER, &[&x], &agent("", &r));
    let x = s.write(&stranger, &[&x], &agent("spam", &r));
    let x = s.write(&r, &[&x], &agent("own", &r));
    // before its author saw that the runner was, and before the coordinator saw that it was
    let has_c = s.write(&OWNER, &[&fleet], &format!("kind add\ncoordinator {}\n", coordinator.key()));
    s.write(&OWNER, &[&has_c], &agent("too-early", &r));
    s.write(&coordinator, &[&has_r], &agent("too-early-too", &r));
    // what follows all those is fine
    s.write(&OWNER, &[&x], &agent("mine", &r));
    s.write(&coordinator, &[&x, &has_c], &agent("theirs", &r));

    let (runners, agents) = s.read().await;
    assert_eq!(runners.iter().map(|r| (r.name.as_str(), r.key.clone())).collect::<Vec<_>>(), [("r", r.hex())]);
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["mine", "theirs"]);
    assert_eq!((agents["mine"].author.clone(), agents["theirs"].author.clone()), (OWNER.hex(), coordinator.hex()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_is_its_starters_to_stop_and_its_runners_to_tell_of() {
    let (r, other, coordinator) = (Who(2), Who(3), Who(4));
    let (mut s, fleet) = Store::new();
    let adds = [runner(&r, "r"), runner(&other, "other"), format!("kind add\ncoordinator {}\n", coordinator.key())].map(|b| s.write(&OWNER, &[&fleet], &b));
    let seen: Vec<&str> = adds.iter().map(|a| a.as_str()).collect();
    let a = s.write(&coordinator, &seen, &agent("a", &r));
    let b = s.write(&OWNER, &[&a], &agent("b", &r));
    // another runner's, its starter's and the owner's word for it
    let mut x = b.clone();
    for (who, kind, rest) in [(&other, "running", "session no\n"), (&coordinator, "ended", "why no\n"), (&OWNER, "stop", ""), (&r, "stop", ""), (&r, "clean", "force yes\n"), (&OWNER, "activity", "is done\n"), (&r, "activity", "is asleep\n"), (&r, "rename", "name c\n")] {
        x = s.write(who, &[&x], &on(kind, &a, rest));
    }
    // about an agent its author hadn't seen, or that is none
    s.write(&r, &[&a], &on("ended", &b, "why out of the blue\n"));
    s.write(&r, &[&x], &on("ended", &fleet, "why no agent\n"));
    let x = s.write(&r, &[&x], &on("running", &a, "session a-1\nsocket /tmp/s\n"));
    let x = s.write(&r, &[&x], &on("running", &b, "session b-1\n"));
    let x = s.write(&r, &[&x], &on("activity", &b, "is silent\nsince 1700000000\n"));
    s.write(&coordinator, &[&x], &on("stop", &a, ""));

    let (_, agents) = s.read().await;
    let (a, b) = (&agents["a"], &agents["b"]);
    assert_eq!((a.status.as_str(), a.session.as_str(), a.socket.as_str(), a.activity.as_str(), a.why.as_str(), a.cleans), ("stopping", "a-1", "/tmp/s", "", "", 0));
    assert_eq!((b.status.as_str(), b.session.as_str(), b.activity.as_str(), b.since, b.why.as_str()), ("running", "b-1", "silent", Some(1700000000), ""));
}

/// What an agent got of its kind is its runner's to say, once, before it runs; and of no other agent
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_is_briefed_once_by_its_runner() {
    let (r, other) = (Who(2), Who(3));
    let (mut s, fleet) = Store::new();
    let adds = [runner(&r, "r"), runner(&other, "other")].map(|b| s.write(&OWNER, &[&fleet], &b));
    let of_kind = agent("a", &r).replace("nonce", "in host\nmodel haiku\nof-kind builder\nnonce");
    let a = s.write(&OWNER, &[&adds[0], &adds[1]], &of_kind);
    let b = s.write(&OWNER, &[&a], &agent("b", &r));
    let c = s.write(&OWNER, &[&b], &of_kind.replace("name a", "name c"));
    let brief = |n: &str| format!("brief sha256:{}\nin container\nreads /{n}\nmodel {n}\n\nYou are {n}.", n.repeat(64));
    let x = s.write(&other, &[&c], &on("briefed", &a, &brief("1")));
    let x = s.write(&OWNER, &[&x], &on("briefed", &a, &brief("2")));
    let x = s.write(&r, &[&x], &on("briefed", &a, &brief("3")));
    let x = s.write(&r, &[&x], &on("briefed", &a, &brief("4")));
    let x = s.write(&r, &[&x], &on("briefed", &b, &brief("5")));
    let x = s.write(&r, &[&x], &on("running", &c, "session c-1\n"));
    s.write(&r, &[&x], &on("briefed", &c, &brief("6")));

    let (_, agents) = s.read().await;
    let is = |n: &str| (agents[n].kind.as_str(), agents[n].brief.as_str(), agents[n].container, agents[n].reads.join(" "), agents[n].model.as_str());
    assert_eq!(is("a"), ("builder", "3".repeat(64).as_str(), true, "/3".to_string(), "3"));
    assert_eq!(is("b"), ("", "", false, String::new(), ""));
    assert_eq!(is("c"), ("builder", "", false, String::new(), "haiku"));
}

/// Two that hadn't seen each other are in the order of the graph and then of their ids, on every node
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_happened_at_once_is_in_one_order() {
    let r = Who(2);
    let (mut s, fleet) = Store::new();
    let add = s.write(&OWNER, &[&fleet], &runner(&r, "r"));
    let mut want = BTreeMap::new();
    for n in 0..6 {
        let a = s.write(&OWNER, &[&add], &agent(&format!("a{n}"), &r));
        let run = s.write(&r, &[&a], &on("running", &a, "session s\n"));
        // said beside each other; and one that's further along than either's first
        let one = s.write(&r, &[&run], &on("activity", &a, "is idle\nnote one\n"));
        let two = s.write(&r, &[&run], &on("activity", &a, "is idle\nnote two\n"));
        let first = s.write(&r, &[&run], &on("ended", &a, "why first\n"));
        s.write(&r, &[&one, &two, &first], &on("ended", &a, "why second\n"));
        // what's said at once with the end counts if it's before it
        let last = [(&one, "one"), (&two, "two")].into_iter().filter(|(id, _)| **id < first).max().map_or("", |(_, n)| n);
        want.insert(format!("a{n}"), ("first".to_string(), last.to_string()));
    }
    let (_, agents) = s.read().await;
    assert_eq!(agents.into_iter().map(|(n, a)| (n, (a.why, a.note))).collect::<BTreeMap<_, _>>(), want);
}

/// One that arrives after others that it's before takes its place all the same
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_arrives_late_takes_its_place() {
    let r = Who(2);
    let (mut s, fleet) = Store::new();
    let add = s.write(&OWNER, &[&fleet], &runner(&r, "r"));
    let a = s.write(&OWNER, &[&add], &agent("a", &r));
    let b = s.write(&OWNER, &[&add], &agent("b", &r));
    let run = s.write(&r, &[&a], &on("running", &a, "session s\n"));
    let said = s.write(&r, &[&run], &on("activity", &a, "is idle\n"));
    s.write(&r, &[&said], &on("ended", &a, "why later\n"));
    // more than a node tells of at once
    for n in 0..150 {
        s.write(&r, &[&b], &on("activity", &b, &format!("is idle\nnote {n}\n")));
    }
    s.write(&r, &[&run], &on("ended", &a, "why first\n"));
    let (_, agents) = s.read().await;
    assert_eq!(agents["a"].why, "first");
}

/// What counts is written as a ntwk of the node's own: an accept for each event that does, which follows the
/// accepts of what that follows
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_accept_follows_the_nearest_accepted_ancestors() {
    let (r, stranger) = (Who(2), Who(3));
    let (mut s, fleet) = Store::new();
    let add = s.write(&OWNER, &[&fleet], &runner(&r, "r"));
    let a = s.write(&OWNER, &[&add], &agent("a", &r));
    let one = s.write(&r, &[&a], &on("running", &a, "session s\n"));
    let two = s.write(&OWNER, &[&a], &on("stop", &a, ""));
    // rejected: one after another, one that joins two, and one that follows only the genesis
    let x = s.write(&stranger, &[&one], &on("stop", &a, ""));
    let y = s.write(&stranger, &[&x], &on("ended", &a, "why x\n"));
    let z = s.write(&stranger, &[&y, &two], &on("ended", &a, "why z\n"));
    let w = s.write(&stranger, &[&fleet], &runner(&stranger, "mine"));
    let after_y = s.write(&r, &[&y], &on("activity", &a, "is idle\n"));
    let after_z = s.write(&r, &[&z], &on("activity", &a, "is done\n"));
    let after_w = s.write(&OWNER, &[&w], &runner(&r, "again"));
    let after_both = s.write(&r, &[&z, &after_y], &on("ended", &a, "why stopped\n"));

    let set = |of: &[&String]| of.iter().map(|x| x.to_string()).collect::<BTreeSet<String>>();
    let want = BTreeMap::from([
        (fleet.clone(), set(&[])),
        (add.clone(), set(&[&fleet])),
        (a.clone(), set(&[&add])),
        (one.clone(), set(&[&a])),
        (two.clone(), set(&[&a])),
        (after_y.clone(), set(&[&one])),
        (after_z, set(&[&one, &two])),
        (after_w, set(&[&fleet])),
        (after_both, set(&[&one, &two, &after_y])),
    ]);
    let (.., wrote) = s.read_with(None).await;
    assert!(wrote.iter().all(|a| a.graph == want), "{wrote:#?}\nwant {want:#?}");
    // three nodes: the same, each in a ntwk of its own
    assert_eq!(wrote.iter().map(|a| &a.producer).collect::<BTreeSet<_>>().len(), 3);
    assert!(wrote[0].ids.is_disjoint(&wrote[1].ids) && wrote[1].ids.is_disjoint(&wrote[2].ids));

    // and one node writes the same events, in whatever order it had these
    let (.., wrote) = s.read_with(Some(("ntwk-node-one", &"07".repeat(32)))).await;
    assert!(wrote.iter().all(|a| a.graph == want && *a == wrote[0]), "{wrote:#?}");
}

/// Run an app on a copy of the first of a store's log, and wait for it to have this many events
async fn again(from: &Path, keep: usize, want: usize) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let node = home.path().join("node");
    std::fs::create_dir_all(node.join("events")).unwrap();
    std::fs::copy(from.join("node/key"), node.join("key")).unwrap();
    for id in stored(from) {
        std::fs::copy(from.join("node/events").join(&id), node.join("events").join(&id)).unwrap();
    }
    let log = std::fs::read_to_string(from.join("node/log")).unwrap();
    std::fs::write(node.join("log"), log.lines().take(keep).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let app = App::run(Options { home: home.path().into(), keys: from.join("keys"), sync: ntwk_syncer::free_address().unwrap(), runner: None, peers_dir: None, as_coordinator: false, controller: None }).await.unwrap();
    app.caught_up().await.unwrap();
    // no more than that comes, either
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stored(home.path()).len(), want);
    home
}

/// Nothing in an output is of its own time: a store from before there was one gets it when an app starts, and
/// gets the same one again, whatever's missing of it. Without its node's key it's a store still, and gets it
/// once the key is back
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_store_gets_the_same_output_whenever_it_is_written() {
    let r = Who(2);
    let (mut s, fleet) = Store::new();
    let add = s.write(&OWNER, &[&fleet], &runner(&r, "r"));
    let a = s.write(&OWNER, &[&add], &agent("a", &r));
    let mut last = a.clone();
    // more than a node tells of at once
    for n in 0..100 {
        last = s.write(if n % 10 == 0 { &OWNER } else { &r }, &[&last], &on("activity", &a, &format!("is idle\nnote {n}\n")));
    }
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir(home.path().join("node")).unwrap();
    std::fs::write(home.path().join("node/key"), "ntwk-node-elsewhere\n").unwrap();
    let app = s.run(home.path(), &(0..s.0.len()).collect::<Vec<_>>()).await;
    app.caught_up().await.unwrap();
    assert_eq!((app.agents().await.unwrap().len(), stored(home.path()).len()), (1, 103), "with no key: as ever, and no output");
    app.stop(ntwk_event::hex_of_id(&a).unwrap()).await.unwrap();
    drop(app);

    std::fs::write(home.path().join("keys/ntwk-node-elsewhere.key"), "07".repeat(32)).unwrap();
    // the vouch, the output's genesis, and an accept of all but the ten that weren't the owner's to say
    let whole = 104 + 1 + 1 + 94;
    let full = again(home.path(), 104, whole).await;
    let first = accepts(full.path(), &fleet);
    assert_eq!(first.graph.len(), 94);
    std::os::unix::fs::symlink(home.path().join("keys"), full.path().join("keys")).unwrap();
    for keep in [whole, 150] {
        assert_eq!(accepts(again(full.path(), keep, whole).await.path(), &fleet), first);
    }
}
