//! The root starts its children again, and dies when it gives up on one, so that whoever runs it can
//! tell.

use std::time::Duration;

use ntwk_agents::runtime;
use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::pack_bridge::Value;

async fn core(root: &ActorHandle) -> Result<String, String> {
    match runtime::call(root, "ntwk:agents/app.core", vec![]).await? {
        Value::String(id) => Ok(id),
        other => Err(format!("{other:?}")),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_core_that_keeps_ending_takes_the_root_with_it_in_the_end() {
    let (home, keys) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let home = home.path().canonicalize().unwrap();
    let sync = ntwk_syncer::free_address().unwrap();
    let rt = runtime::start(&home, &home, keys.path(), vec![sync.clone()], None, true).unwrap();
    let root = rt.spawn_root(&home, vec![sync.clone()], false, false, None).await.unwrap();
    let args = [home.to_str().unwrap(), &sync, "", "", "", "", ntwk_host::NODE_MANIFEST];
    runtime::call(&root, "ntwk:agents/app.setup-runner", args.iter().map(|a| Value::String(a.to_string())).collect()).await.unwrap();

    // five times it's started again
    for n in 1..=5 {
        let was = core(&root).await.unwrap();
        rt.stop(TheaterId::parse(&was).unwrap()).await.unwrap();
        let mut now = was.clone();
        for _ in 0..200 {
            now = core(&root).await.unwrap_or(was.clone());
            if now != was {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_ne!(now, was, "restart {n}");
    }
    // and then the root goes too
    rt.stop(TheaterId::parse(&core(&root).await.unwrap()).unwrap()).await.unwrap();
    for _ in 0..200 {
        if core(&root).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the root is still up, without a core");
}
