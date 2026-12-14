//! Send immutable jobs to a single worker. No browser handle crosses this boundary.
use super::{FAILED, Message};
use crate::import::{Flow, Job, Measurements};
use std::{
    path::PathBuf,
    sync::mpsc::{self, SyncSender},
    thread::JoinHandle,
};
use tao::event_loop::EventLoopProxy;

pub(super) struct Worker {
    sender: Option<SyncSender<Job>>,
    thread: Option<JoinHandle<Measurements>>,
    pub busy: bool,
}

impl Worker {
    pub fn start(directory: PathBuf, proxy: EventLoopProxy<Message>) -> Result<Self, String> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("local-import".into())
            .spawn(move || {
                let mut flow = Flow::new(directory);
                for job in receiver {
                    let view = flow.dispatch(job);
                    if proxy.send_event(Message::ImportResult(view)).is_err() {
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
