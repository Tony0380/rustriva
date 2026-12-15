use super::*;
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;

const TEXT: &[u8] = "Synthetic attachment\r\nCaffè.\n".as_bytes();

fn fixture(
    reply: impl FnOnce(TcpStream) + Send + 'static,
) -> (Address, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address =
        Address::parse(&format!("http://{}/notes", listener.local_addr().unwrap())).unwrap();
    let server = thread::spawn(move || {
        let (mut client, _) = listener.accept().unwrap();
        client.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        let mut reader = BufReader::new(&mut client);
        let mut request = String::new();
        loop {
            let start = request.len();
            assert_ne!(reader.read_line(&mut request).unwrap(), 0);
            if &request[start..] == "\r\n" {
                break;
            }
        }
        reply(client);
        request
    });
    (address, server)
}

fn reply_text(client: &mut TcpStream, body: &[u8]) {
    write!(
        client,
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=UTF-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .unwrap();
    client.write_all(body).unwrap();
}

#[test]
fn accepts_only_strict_absolute_http_addresses_without_userinfo_or_query() {
    for rejected in [
        "file:///tmp/notes.txt",
        "ftp://example.invalid/notes.txt",
        "blob:https://example.invalid/item",
        "https:user@example.invalid/notes",
        "https://user:pass@example.invalid/notes",
        "https://@example.invalid/notes",
        "https:///example.invalid/notes",
        "https://example.invalid\\notes",
        "https://example.invalid/notes\r\n",
        "https://example.invalid/notes?secret=value",
        "https://example.invalid/notes?",
    ] {
        assert!(Address::parse(rejected).is_none(), "{rejected:?}");
    }
    assert_eq!(
        Address::parse("HTTPS://example.invalid/notes#example?fragment")
            .unwrap()
            .as_str(),
        "https://example.invalid/notes"
    );
    assert!(Address::parse("http://[::1]:8000/notes").is_some());
}

#[test]
fn fetches_text_with_only_an_anonymous_request() {
    let (address, server) = fixture(|mut client| reply_text(&mut client, TEXT));
    let cancel = AtomicBool::new(false);
    assert_eq!(
        fetch_text(&address, &cancel, TRANSFER_TIMEOUT, IO_TIMEOUT).unwrap(),
        TEXT
    );
    let request = server.join().unwrap().to_ascii_lowercase();
    assert!(request.starts_with("get /notes http/1.1\r\n"));
    assert!(request.contains("\r\naccept: text/plain\r\n"));
    assert!(request.contains("\r\naccept-encoding: identity\r\n"));
    for name in ["authorization", "cookie", "proxy-authorization", "referer"] {
        assert!(!request.contains(&format!("\r\n{name}:")));
    }
}

#[test]
fn refuses_to_follow_a_redirect() {
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let redirect = target.local_addr().unwrap();
    let (address, server) = fixture(move |mut client| {
        write!(
            client,
            "HTTP/1.1 302 Found\r\nLocation: http://{redirect}/second\r\n\
             Set-Cookie: synthetic=one\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
    });
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("notes.txt");
    assert_eq!(
        save_text(&address, &destination, &AtomicBool::new(false)),
        Err(Error::InvalidResponse)
    );
    server.join().unwrap();
    assert_eq!(
        target.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn malformed_binary_partial_and_oversize_responses_never_publish() {
    let cases: &[(&str, &[u8], Error)] = &[
        (
            "Content-Type: application/pdf\r\nContent-Length: 4",
            b"%PDF",
            Error::UnsupportedContent,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 4",
            b"MZ\x00\x01",
            Error::UnsupportedContent,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 2",
            b"\xc3\x28",
            Error::UnsupportedContent,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 5",
            b"cut",
            Error::InvalidResponse,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 1048577",
            b"",
            Error::TooLarge,
        ),
        (
            "Content-Type: text/plain\r\nContent-Encoding: gzip\r\nContent-Length: 0",
            b"",
            Error::UnsupportedContent,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 0\r\nContent-Length: 0",
            b"",
            Error::InvalidResponse,
        ),
        (
            "Content-Type: text/plain\r\nContent-Length: 0\r\nContent-Range: bytes 0-0/1",
            b"",
            Error::InvalidResponse,
        ),
        (
            "Content-Type: text/plain\r\nTransfer-Encoding: chunked",
            b"0\r\n\r\n",
            Error::InvalidResponse,
        ),
        ("Content-Type: text/plain", b"", Error::InvalidResponse),
    ];
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("notes.txt");
    for &(headers, body, expected) in cases {
        let (address, server) = fixture(move |mut client| {
            write!(
                client,
                "HTTP/1.1 200 OK\r\n{headers}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            // The client may reject the headers and close before the body is written.
            let _ = client.write_all(body);
        });
        let result = save_text(&address, &destination, &AtomicBool::new(false));
        server.join().unwrap();
        assert_eq!(result, Err(expected), "{headers}");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

#[test]
fn stalled_response_times_out_and_cancellation_during_read_wins() {
    let cancel = AtomicBool::new(false);
    let (release, stalled) = mpsc::channel();
    let (address, server) = fixture(move |mut client| {
        client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\na")
            .unwrap();
        let _ = stalled.recv_timeout(Duration::from_secs(2));
    });
    let result = fetch_text(
        &address,
        &cancel,
        TRANSFER_TIMEOUT,
        Duration::from_millis(200),
    );
    let _ = release.send(());
    server.join().unwrap();
    assert_eq!(result, Err(Error::Network));

    let (received, awaiting) = mpsc::channel();
    let (release, blocked) = mpsc::channel();
    let (address, server) = fixture(move |mut client| {
        client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\na")
            .unwrap();
        received.send(()).unwrap();
        blocked.recv_timeout(IO_TIMEOUT).unwrap();
        let _ = client.write_all(b"b");
    });
    thread::scope(|scope| {
        let transfer = scope.spawn(|| fetch_text(&address, &cancel, TRANSFER_TIMEOUT, IO_TIMEOUT));
        awaiting.recv_timeout(IO_TIMEOUT).unwrap();
        cancel.store(true, Ordering::Relaxed);
        release.send(()).unwrap();
        assert_eq!(transfer.join().unwrap(), Err(Error::Cancelled));
    });
    server.join().unwrap();
}

#[test]
fn destination_rules_protect_existing_and_misleading_paths() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("already.txt");
    fs::write(&destination, b"existing data").unwrap();
    assert_eq!(
        checked_destination(&destination),
        Err(Error::DestinationExists)
    );
    assert_eq!(fs::read(destination).unwrap(), b"existing data");
    for name in [
        "relative.txt",
        "x.txt:other",
        "download.exe",
        "x.txt.",
        "x .txt",
        ".txt",
        "x\u{202e}.txt",
    ] {
        assert_eq!(
            checked_destination(Path::new(name)),
            Err(Error::InvalidDestination)
        );
        if name != "relative.txt" {
            assert_eq!(
                checked_destination(&root.path().join(name)),
                Err(Error::InvalidDestination)
            );
        }
    }
    #[cfg(windows)]
    for name in ["NUL.txt", "PRN.foo.txt", "com¹.txt", "LPT9.txt"] {
        assert_eq!(
            checked_destination(&root.path().join(name)),
            Err(Error::InvalidDestination)
        );
    }
}

#[test]
fn stage_rolls_back_on_marker_failure_cancel_and_publish_collision() {
    let root = tempfile::tempdir().unwrap();
    let destination = checked_destination(&root.path().join("notes.txt")).unwrap();
    let cancel = AtomicBool::new(false);
    assert_eq!(
        publish(TEXT, &destination, &cancel, |_| Err(io::Error::other(
            "no marker"
        ))),
        Err(Error::Protection)
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    assert_eq!(
        publish(TEXT, &destination, &cancel, |_| {
            cancel.store(true, Ordering::Relaxed);
            Ok(())
        }),
        Err(Error::Cancelled)
    );
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    cancel.store(false, Ordering::Relaxed);
    assert_eq!(
        publish(TEXT, &destination, &cancel, |path| {
            assert!(!destination.exists());
            assert_eq!(fs::read(path)?, TEXT);
            fs::write(&destination, b"concurrent file")
        }),
        Err(Error::DestinationExists)
    );
    assert_eq!(fs::read(destination).unwrap(), b"concurrent file");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn saved_text_has_platform_provenance_after_publication() {
    let root = tempfile::tempdir().unwrap();
    let destination = root.path().join("notes.txt");
    let (address, server) = fixture(|mut client| reply_text(&mut client, TEXT));
    let result = save_text(&address, &destination, &AtomicBool::new(false));
    server.join().unwrap();
    assert_eq!(result, Ok(TEXT.len() as u64));
    assert_eq!(fs::read(&destination).unwrap(), TEXT);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);

    #[cfg(windows)]
    {
        let mut stream = destination.as_os_str().to_os_string();
        stream.push(":Zone.Identifier");
        assert_eq!(fs::read(stream).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    }
    #[cfg(target_os = "macos")]
    {
        let marker = std::process::Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(destination)
            .output()
            .unwrap();
        assert!(marker.status.success());
        assert!(marker.stdout.starts_with(b"0081;"));
    }
}
