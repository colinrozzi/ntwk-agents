//! What a node's accepting ntwks say (ntwk's accepting/README.md), read from its store as any reader could:
//! with no word from the app.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use ntwk_accepting::{accepted, accepting_of};
use ntwk_event::{id_of, parse, vouched};

/// The accepting ntwk of a fleet
#[derive(Debug, Clone, PartialEq)]
pub struct Accepts {
    /// its genesis's id, and every accept's
    pub ids: BTreeSet<String>,
    /// the node's key
    pub producer: String,
    /// the events accepted, and for each the events that its accept's parents accept. None for the genesis's,
    /// whose accept follows the output's genesis
    pub graph: BTreeMap<String, BTreeSet<String>>,
}

/// The ids in a store, as its log has them
pub fn stored(home: &Path) -> Vec<String> {
    std::fs::read_to_string(home.join("node/log")).unwrap_or_default().lines().map(|l| l.split(' ').next().unwrap().to_string()).collect()
}

/// A fleet's accepting ntwk in this home's store. There's one: a node has none of another's
pub fn accepts(home: &Path, fleet: &str) -> Accepts {
    let files: Vec<Vec<u8>> = stored(home).iter().map(|id| std::fs::read(home.join("node/events").join(id)).unwrap()).collect();
    let events: Vec<_> = files.iter().map(|f| parse(&f[64..]).unwrap()).collect();
    let of: Vec<_> = events.iter().filter(|e| accepting_of(e).is_some_and(|(input, _)| input == fleet)).collect();
    assert_eq!(of.len(), 1, "one accepting ntwk of {fleet}");
    let genesis = of[0];
    assert!(events.iter().any(|e| vouched(e).as_ref() == Some(&genesis.author)), "whose node it is, is said");

    let mine: Vec<_> = events.iter().filter(|e| e.ntwk.as_ref() == Some(&genesis.id)).collect();
    let by_accept: BTreeMap<&str, String> = mine.iter().map(|e| (e.id.as_str(), accepted(e).expect("an accept"))).collect();
    let mut graph = BTreeMap::new();
    for e in &mine {
        assert_eq!(e.author, genesis.author);
        let event = &by_accept[e.id.as_str()];
        let follows: BTreeSet<String> = e.parents.iter().filter(|p| *p != event && **p != genesis.id).map(|p| by_accept[p.as_str()].clone()).collect();
        assert_eq!(e.parents.contains(&genesis.id), follows.is_empty(), "it follows the output's genesis, or accepts");
        assert!(graph.insert(event.clone(), follows).is_none(), "accepted once");
    }
    let ids = mine.iter().map(|e| e.id.clone()).chain([genesis.id.clone()]).collect();
    Accepts { ids, producer: genesis.author.clone(), graph }
}

// agents.rs has no use for it
#[allow(dead_code)]
/// What the parents of an event's accept should accept, by the input alone: its parents or, for one that
/// isn't in `counted`, that one's nearest ancestors that are
pub fn nearest(home: &Path, event: &str, counted: &BTreeSet<&String>) -> BTreeSet<String> {
    let file = std::fs::read(home.join("node/events").join(event)).unwrap();
    assert_eq!(id_of(&file[64..]), event);
    let parents = parse(&file[64..]).unwrap().parents;
    parents.into_iter().flat_map(|p| if counted.contains(&p) { BTreeSet::from([p]) } else { nearest(home, &p, counted) }).collect()
}
