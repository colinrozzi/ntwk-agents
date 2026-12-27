//! What counts, whoever wrote it: fleets of events signed here, as a node that doesn't refuse what
//! ntwk-agents does could write them, read by an app on its own.

use std::collections::BTreeMap;
use std::path::Path;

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
        App::run(Options { home: home.into(), keys, sync: ntwk_syncer::free_address().unwrap(), runner: None, peers_dir: None, as_coordinator: false }).await.unwrap()
    }

    /// What an app makes of these, once it has read them all: the runners, and the agents by name. It's
    /// the same whatever order they came in
    async fn read(&self) -> (Vec<Runner>, BTreeMap<String, Agent>) {
        let written: Vec<usize> = (0..self.0.len()).collect();
        // every other one first, and those last to first: most come before what they follow
        let mixed = written.iter().rev().filter(|i| *i % 2 == 0).chain(written.iter().filter(|i| *i % 2 == 1)).copied().collect();
        let mut all = Vec::new();
        for order in [written.clone(), written.into_iter().rev().collect(), mixed] {
            let home = tempfile::tempdir().unwrap();
            let app = self.run(home.path(), &order).await;
            assert_eq!(app.caught_up().await.unwrap(), None, "it's connected to no one");
            let agents = app.agents().await.unwrap().into_iter().map(|a| (a.name.clone(), a)).collect();
            all.push((app.runners().await.unwrap(), agents));
        }
        assert!(all.iter().all(|x| format!("{x:?}") == format!("{:?}", all[0])), "whatever order they came in: {all:#?}");
        all.pop().unwrap()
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
