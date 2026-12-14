//! Send immutable jobs to a single worker. No browser handle crosses this boundary.
use super::{FAILED, Message, Route};
use crate::import::{Flow, Job, Measurements, Request};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
};

pub(super) struct Worker {
    sender: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<Measurements>>,
    pub busy: bool,
}

impl Worker {
    pub fn start(directory: PathBuf, profile: u128, proxy: Route) -> Result<Self, String> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("local-import".into())
            .spawn(move || {
                let mut flow = Flow::new(directory, profile);
                for job in receiver {
                    let event = match job {
                        Job::Request(Request::OpenImport { token }) => match flow.open_item(&token)
                        {
                            Ok(url) => Message::OpenImport(url),
                            Err(code) => {
                                Message::ImportResult(json!({"kind":"error","error":code}))
                            }
                        },
                        other => Message::ImportResult(flow.dispatch(other)),
                    };
                    if proxy.send_event(event).is_err() {
                        break;
                    }
                }
                flow.measurements
            })
            .map_err(|_| FAILED)?;
        Ok(Self {
            sender: Some(sender),
            thread: Some(thread),
            busy: false,
        })
    }

    pub fn send(&mut self, job: Job) -> Result<(), String> {
        if self.busy {
            return Err(FAILED.into());
        }
        self.sender
            .as_ref()
            .ok_or(FAILED)?
            .try_send(job)
            .map_err(|_| FAILED)?;
        self.busy = true;
        Ok(())
    }

    pub fn finish(&mut self) -> Result<Measurements, String> {
        drop(self.sender.take());
        self.thread
            .take()
            .ok_or(FAILED)?
            .join()
            .map_err(|_| FAILED.into())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.finish();
        }
    }
}
