use super::*;
use rustriva_store::{DesktopStore, StoreError};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::AtomicUsize,
    time::Instant,
};

const URL: &str = "https://activation.test/explicit?q=one#two";
const CHILD_GRAPH: &str = "RUSTRIVA_LINK_ACTIVATION_TEST_CHILD_GRAPH";
const LOCK_CONFLICT: &str = "activation fixture found its profile writer";

fn graph(root: &Path, profile: u8) -> PathBuf {
    let graph = root.join(format!("profile-{profile}")).join("Desktop-0.4");
    fs::create_dir_all(&graph).unwrap();
    graph
}

fn dial(endpoint: &Endpoint) -> Pipe {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(pipe) = endpoint.connect().unwrap() {
            return pipe;
        }
        assert!(Instant::now() < until);
        thread::sleep(POLL);
    }
}

#[test]
fn cold_absent_profile_uses_store_authority_without_creating_relay_files() {
    let scratch = tempfile::tempdir().unwrap();
    let graph = scratch.path().join("Desktop-0.4");
    assert_eq!(forward(&graph, 1, URL).unwrap_err(), UNAVAILABLE);
    assert!(!graph.exists());

    fs::create_dir(&graph).unwrap();
    let store = DesktopStore::open(&graph, 1).unwrap();
    assert!(matches!(
        DesktopStore::open(&graph, 1),
        Err(StoreError::ProfileInUse)
    ));
    let endpoint = Endpoint::from_graph(&graph, 1).unwrap();
    assert!(endpoint.connect().unwrap().is_none());
    let start = Instant::now();
    assert_eq!(forward(&graph, 1, URL).unwrap_err(), UNAVAILABLE);
    assert!(start.elapsed() < Duration::from_secs(5));
    drop(endpoint);
    drop(store);
    assert!(DesktopStore::open(&graph, 1).is_ok());
}

#[test]
fn process_forward() {
    let Some(graph) = std::env::var_os(CHILD_GRAPH) else {
        return;
    };
    let graph = Path::new(&graph);
    match DesktopStore::open(graph, 1) {
        Err(StoreError::ProfileInUse) => {}
        _ => panic!("Expected an actual writer conflict in the second process"),
    }
    writeln!(std::io::stdout(), "{LOCK_CONFLICT}").unwrap();
    forward(graph, 1, URL).unwrap();
}

#[test]
fn warm_second_process_waits_for_the_lock_winners_listener_and_opens_once() {
    let scratch = tempfile::tempdir().unwrap();
    let graph = graph(scratch.path(), 1);
    let store = DesktopStore::open(&graph, 1).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "link_activation::windows::tests::process_forward",
            "--nocapture",
        ])
        .env(CHILD_GRAPH, &graph)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (writer_found, writer) = mpsc::channel();
    let output = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if line == LOCK_CONFLICT {
                let _ = writer_found.send(());
            }
        }
    });
    // The losing process has observed the real writer before its pipe is created.
    if writer.recv_timeout(Duration::from_secs(3)).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        reader.join().unwrap();
        panic!("The second process never reported the writer conflict");
    }
    let (send, receive) = mpsc::channel();
    let listener = Listener::start(&graph, 1, move |request| send.send(request).unwrap()).unwrap();

    let dispatch = receive.recv_timeout(Duration::from_secs(4));
    if let Ok(request) = dispatch {
        request.handle(true, |profile, url| {
            assert_eq!(profile, 1);
            assert_eq!(url, URL);
            Ok(())
        });
    } else {
        let _ = child.kill();
        let _ = child.wait();
        reader.join().unwrap();
        panic!("No explicit request arrived from the lock loser");
    }
    assert!(child.wait().unwrap().success());
    reader.join().unwrap();
    assert!(receive.recv_timeout(Duration::from_millis(150)).is_err());
    let before = fs::read_dir(&graph).unwrap().count();
    drop(listener);
    let endpoint = Endpoint::from_graph(&graph, 1).unwrap();
    assert!(endpoint.connect().unwrap().is_none());
    assert_eq!(fs::read_dir(&graph).unwrap().count(), before);
    drop(endpoint);
    drop(store);
    assert!(DesktopStore::open(&graph, 1).is_ok());
}

#[test]
fn wrong_scope_and_bad_messages_do_not_reach_the_owner() {
    let scratch = tempfile::tempdir().unwrap();
    let first = graph(scratch.path(), 1);
    let second = graph(scratch.path(), 2);
    let _first_store = DesktopStore::open(&first, 1).unwrap();
    let _second_store = DesktopStore::open(&second, 2).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    let opens = count.clone();
    let _listener = Listener::start(&first, 1, move |request| {
        opens.fetch_add(1, Ordering::Relaxed);
        request.handle(true, |_, _| Ok(()));
    })
    .unwrap();
    let endpoint = Endpoint::from_graph(&first, 1).unwrap();
    assert!(endpoint.listen(MAX_FRAME as u32).is_err());
    assert!(
        Endpoint::from_graph(&first, 2)
            .unwrap()
            .connect()
            .unwrap()
            .is_none()
    );
    assert!(
        Endpoint::from_graph(&second, 1)
            .unwrap()
            .connect()
            .unwrap()
            .is_none()
    );
    assert!(
        Endpoint::from_graph(&second, 2)
            .unwrap()
            .connect()
            .unwrap()
            .is_none()
    );
    let alias = graph(scratch.path(), 3);
    fs::hard_link(first.join("profile.lock"), alias.join("profile.lock")).unwrap();
    assert!(
        Endpoint::from_graph(&alias, 1)
            .unwrap()
            .connect()
            .unwrap()
            .is_none()
    );

    for build in [
        |now| frame(2, now + 800, URL),
        |now| frame(1, now, URL),
        |now| frame(1, now + REQUEST_MS + 800, URL),
        |now| frame(1, now + 800, "https://user:pass@activation.test/"),
        |now| frame(1, now + 800, "file:///synthetic"),
        |now| frame(1, now + 800, "https:///activation.test/"),
    ] {
        let pipe = dial(&endpoint);
        pipe.write(&build(tick())).unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            match pipe.read(&mut [0; 1]) {
                Err(_) => break,
                Ok(None) => thread::sleep(POLL),
                Ok(Some(_)) => panic!("Invalid request was acknowledged"),
            }
            assert!(Instant::now() < until);
        }
    }
    assert_eq!(count.load(Ordering::Relaxed), 0);
    forward(&first, 1, URL).unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn receiving_policy_denial_acknowledges_without_calling_the_load_path() {
    let scratch = tempfile::tempdir().unwrap();
    let graph = graph(scratch.path(), 2);
    let _store = DesktopStore::open(&graph, 2).unwrap();
    let (send, receive) = mpsc::channel();
    let _listener = Listener::start(&graph, 2, move |request| send.send(request).unwrap()).unwrap();
    thread::scope(|scope| {
        let client = scope.spawn(|| forward(&graph, 2, URL));
        receive
            .recv_timeout(Duration::from_secs(3))
            .unwrap()
            .handle(false, |_, _| {
                panic!("Policy-denied link reached the load path")
            });
        assert_eq!(client.join().unwrap().unwrap_err(), DENIED);
    });
}

#[test]
fn expired_or_disconnected_requests_cannot_open_from_the_queue() {
    let scratch = tempfile::tempdir().unwrap();
    let graph = graph(scratch.path(), 1);
    let _store = DesktopStore::open(&graph, 1).unwrap();
    let (send, receive) = mpsc::channel();
    let listener = Listener::start(&graph, 1, move |request| send.send(request).unwrap()).unwrap();
    thread::scope(|scope| {
        let client = scope.spawn(|| forward(&graph, 1, URL));
        let stale = receive.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(client.join().unwrap().unwrap_err(), UNKNOWN);
        stale.handle(true, |_, _| panic!("Expired link reached the load path"));
    });

    let endpoint = Endpoint::from_graph(&graph, 1).unwrap();
    let pipe = dial(&endpoint);
    pipe.write(&frame(1, tick() + REQUEST_MS, URL)).unwrap();
    let pending = receive.recv_timeout(Duration::from_secs(2)).unwrap();
    drop(pipe);
    pending.handle(true, |_, _| {
        panic!("Disconnected link reached the load path")
    });
    drop(listener);
    assert!(endpoint.connect().unwrap().is_none());
}

#[test]
fn nonlocal_or_reparsed_profile_paths_are_not_relay_endpoints() {
    for path in [
        r"relative\Desktop-0.4",
        r"\\host\share\Desktop-0.4",
        r"\\.\pipe\Rustriva",
    ] {
        assert!(Endpoint::from_graph(Path::new(path), 1).is_err());
    }
    let scratch = tempfile::tempdir().unwrap();
    let graph = graph(scratch.path(), 1);
    let _store = DesktopStore::open(&graph, 1).unwrap();
    let alias = scratch.path().join("alias");
    match std::os::windows::fs::symlink_dir(graph.parent().unwrap(), &alias) {
        Ok(()) => assert!(Endpoint::from_graph(&alias.join("Desktop-0.4"), 1).is_err()),
        Err(error) if error.raw_os_error() == Some(1314) => {
            eprintln!("Windows symlink privilege unavailable for the reparse-point fixture");
        }
        Err(error) => panic!("Cannot create synthetic reparse point: {error}"),
    }
}
