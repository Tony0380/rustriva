//! Explicit HTTP(S) activation for a regular desktop.

const MAX_URL: usize = 4096;

pub fn address(raw: &str) -> Option<String> {
    if raw.len() > MAX_URL
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let (_, target) = raw.split_once("://")?;
    let authority = target.split(['/', '?', '#']).next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    crate::options::address(raw)
}

#[cfg(windows)]
pub use windows::{Listener, Request, forward};

#[cfg(windows)]
mod windows {
    use super::{MAX_URL, address};
    use rustriva_webview2_filter::link_activation::{Endpoint, Pipe, tick};
    use std::{
        path::Path,
        sync::{
            Arc, Weak,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };

    const VERSION: &[u8; 3] = b"RA\x01";
    const HEADER: usize = VERSION.len() + 1 + size_of::<u64>();
    const MAX_FRAME: usize = HEADER + MAX_URL;
    const CONNECT_MS: u64 = 2200;
    const REQUEST_MS: u64 = 1600;
    const FIRST_READ_MS: u64 = 500;
    const POLL: Duration = Duration::from_millis(10);
    const LISTEN_POLL: Duration = Duration::from_millis(100);
    const UNAVAILABLE: &str = "The open desktop profile could not receive the link.";
    const DENIED: &str = "External activation is disabled by the open desktop profile.";
    const FAILED: &str = "The open desktop profile could not complete the link request.";
    const UNKNOWN: &str = "The link was not acknowledged. Check the open profile before retrying.";

    #[repr(u8)]
    enum Reply {
        Opened = 1,
        Denied,
        Failed,
    }

    fn frame(profile: u8, until: u64, url: &str) -> Vec<u8> {
        let mut frame = Vec::with_capacity(HEADER + url.len());
        frame.extend_from_slice(VERSION);
        frame.push(profile);
        frame.extend_from_slice(&until.to_le_bytes());
        frame.extend_from_slice(url.as_bytes());
        frame
    }

    fn decode(frame: &[u8], profile: u8, now: u64) -> Option<(u64, String)> {
        let (header, bytes) = frame.split_at_checked(HEADER)?;
        let (version, scope) = header.split_at(VERSION.len());
        if version != VERSION || scope[0] != profile {
            return None;
        }
        let until = u64::from_le_bytes(scope[1..].try_into().ok()?);
        if until <= now || until > now.saturating_add(REQUEST_MS) {
            return None;
        }
        Some((until, address(std::str::from_utf8(bytes).ok()?)?))
    }

    /// Call only after a typed lock conflict on the requested regular profile.
    /// Retry locating the pipe while the lock winner starts. Send the URL once.
    pub fn forward(graph: &Path, profile: u8, raw: &str) -> Result<(), String> {
        let url = address(raw).ok_or("Invalid external address.")?;
        let endpoint = Endpoint::from_graph(graph, profile).map_err(|_| UNAVAILABLE)?;
        let connecting = tick() + CONNECT_MS;
        let pipe = loop {
            if tick() >= connecting {
                return Err(UNAVAILABLE.into());
            }
            if let Some(pipe) = endpoint.connect().map_err(|_| UNAVAILABLE)? {
                break pipe;
            }
            thread::sleep(POLL);
        };
        let until = tick() + REQUEST_MS;
        pipe.write(&frame(profile, until, &url))
            .map_err(|_| UNKNOWN)?;
        let mut reply = [0; 1];
        while tick() < until {
            match pipe.read(&mut reply).map_err(|_| UNKNOWN)? {
                Some(1) if reply[0] == Reply::Opened as u8 => return Ok(()),
                Some(1) if reply[0] == Reply::Denied as u8 => return Err(DENIED.into()),
                Some(1) if reply[0] == Reply::Failed as u8 => return Err(FAILED.into()),
                Some(_) => return Err(UNKNOWN.into()),
                None => thread::sleep(POLL),
            }
        }
        Err(UNKNOWN.into())
    }

    struct Pending(Arc<Pipe>);

    /// One request to be consumed by the owning profile's UI thread.
    pub struct Request {
        profile: u8,
        url: String,
        until: u64,
        pending: Weak<Pending>,
        reply: mpsc::Sender<Reply>,
    }

    impl Request {
        /// Apply the receiving profile's policy before any persistence or renderer action.
        /// The callback may only use the exact already-open profile supplied here.
        pub fn handle(self, allowed: bool, open: impl FnOnce(u8, &str) -> Result<(), String>) {
            if tick() >= self.until
                || !self
                    .pending
                    .upgrade()
                    .is_some_and(|pending| matches!(pending.0.pending(), Ok(0)))
            {
                return;
            }
            let reply = if !allowed {
                Reply::Denied
            } else if open(self.profile, &self.url).is_ok() {
                Reply::Opened
            } else {
                Reply::Failed
            };
            let _ = self.reply.send(reply);
        }
    }

    /// Keep this alive only while the matching desktop-store writer is held.
    pub struct Listener {
        running: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
    }

    impl Listener {
        pub fn start(
            graph: &Path,
            profile: u8,
            dispatch: impl Fn(Request) + Send + 'static,
        ) -> Result<Self, String> {
            let endpoint = Endpoint::from_graph(graph, profile).map_err(|_| UNAVAILABLE)?;
            let pipe = Arc::new(endpoint.listen(MAX_FRAME as u32).map_err(|_| UNAVAILABLE)?);
            let running = Arc::new(AtomicBool::new(true));
            let active = running.clone();
            let worker = thread::Builder::new()
                .name("external-activation".into())
                .spawn(move || {
                    let _endpoint = endpoint;
                    while active.load(Ordering::Acquire) {
                        match pipe.accept() {
                            Ok(true) => {
                                exchange(&pipe, &active, profile, &dispatch);
                                if pipe.disconnect().is_err() {
                                    break;
                                }
                            }
                            Ok(false) => thread::park_timeout(LISTEN_POLL),
                            Err(_) => break,
                        }
                    }
                })
                .map_err(|_| UNAVAILABLE)?;
            Ok(Self {
                running,
                worker: Some(worker),
            })
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            self.running.store(false, Ordering::Release);
            if let Some(worker) = self.worker.take() {
                worker.thread().unpark();
                let _ = worker.join();
            }
        }
    }

    fn active(running: &AtomicBool, until: u64) -> bool {
        running.load(Ordering::Acquire) && tick() < until
    }

    fn exchange(pipe: &Arc<Pipe>, running: &AtomicBool, profile: u8, dispatch: &impl Fn(Request)) {
        let first_read = tick() + FIRST_READ_MS;
        let mut buffer = [0; MAX_FRAME];
        let frame = loop {
            if !active(running, first_read) {
                return;
            }
            match pipe.read(&mut buffer) {
                Ok(Some(length)) => break &buffer[..length],
                Ok(None) => thread::park_timeout(POLL),
                Err(_) => return,
            }
        };
        let Some((until, url)) = decode(frame, profile, tick()) else {
            return;
        };
        // A request owns no server handle and expires as soon as this connection ends.
        let pending = Arc::new(Pending(pipe.clone()));
        let (reply, result) = mpsc::channel();
        dispatch(Request {
            profile,
            url,
            until,
            pending: Arc::downgrade(&pending),
            reply,
        });
        while active(running, until) && matches!(pipe.pending(), Ok(0)) {
            match result.try_recv() {
                Ok(reply) => {
                    drop(pending);
                    if pipe.write(&[reply as u8]).is_ok() {
                        // DisconnectNamedPipe would discard an unread acknowledgement.
                        // Allow the client to read and close without an unbounded flush.
                        while active(running, until) && pipe.pending().is_ok() {
                            thread::park_timeout(POLL);
                        }
                    }
                    return;
                }
                Err(mpsc::TryRecvError::Disconnected) => return,
                Err(mpsc::TryRecvError::Empty) => thread::park_timeout(POLL),
            }
        }
    }

    #[cfg(test)]
    mod tests;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_one_explicit_http_address_without_url_parser_repair() {
        for (raw, expected) in [
            ("https://EXAMPLE.test", "https://example.test/"),
            (
                "http://[::1]:8040/a%20b?q=one#two",
                "http://[::1]:8040/a%20b?q=one#two",
            ),
        ] {
            assert_eq!(address(raw).as_deref(), Some(expected));
        }
        for raw in [
            "https:example.test",
            "https:///example.test",
            "https:////example.test",
            "https://@example.test",
            "https://user@example.test",
            "https://:pass@example.test",
            "https://example.test/a b",
            "https://example.test/a\n",
            "https://example.test\\@other.test",
            "https://example.test\\repaired",
            "https://example.test/NUL\0",
            "file:///test",
            "data:text/html,test",
        ] {
            assert!(address(raw).is_none(), "{raw:?}");
        }
        assert!(address(&format!("https://example.test/{}", "a".repeat(MAX_URL))).is_none());
    }
}
