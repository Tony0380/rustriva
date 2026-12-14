//! Loopback integration check. Use the same command path as the desktop and
//! deliberately deliver a real title read after detaching and reattaching A.
use super::{Host, Message, Profile, Read, Session};
use rustriva_mcp::Action;
use std::path::Path;

pub(super) fn matches_toolbar_save(book: &crate::saved::Book) -> bool {
    let [original, study] = book.layouts.as_slice() else {
        return false;
    };
    let [pinned, grouped, active] = study.tabs.as_slice() else {
        return false;
    };
    let [group] = study.groups.as_slice() else {
        return false;
    };
    book.active == 1
        && book.language == "it"
        && book.compact
        && *original == crate::saved::Book::default().layouts[0]
        && study.name == "Synthetic"
        && study.selected == 2
        && study.tabs.iter().all(|t| t.address.is_none())
        && pinned.pinned
        && pinned.group.is_none()
        && !grouped.pinned
        && grouped.group == Some(group.id)
        && !active.pinned
        && active.group.is_none()
        && group.name == "Research"
        && group.color == "green"
        && group.collapsed
}

pub(super) struct Probe {
    address: String,
    phase: Phase,
}

enum Phase {
    Start,
    First,
    Second {
        workspace: u32,
        delayed: Read,
        title: String,
    },
    Returned,
    Restored,
}

impl Probe {
    pub(super) fn new(port: u16) -> Self {
        Self {
            address: format!("http://127.0.0.1:{port}/duplicate"),
            phase: Phase::Start,
        }
    }

    pub(super) fn step(
        &mut self,
        host: &mut Host,
        dir: &Path,
        event: Message,
    ) -> Result<bool, String> {
        match event {
            Message::Shell(raw) if raw == "ready" && matches!(self.phase, Phase::Start) => {
                host.render();
                self.phase = Phase::First;
                host.action(Action::Navigate {
                    url: self.address.clone(),
                })?;
            }
            Message::Title(read, title)
                if host.controller.accept_title(host.session.tab().id, &read) =>
            {
                match &self.phase {
                    Phase::First if title == "Instance 1" => {
                        self.phase = Phase::Second {
                            workspace: host.session.space().id,
                            delayed: read,
                            title,
                        };
                        host.action(Action::CreateWorkspace {
                            name: "Duplicate".into(),
                        })?;
                        host.action(Action::NewTab)?;
                        host.action(Action::Navigate {
                            url: self.address.clone(),
                        })?;
                    }
                    Phase::Second {
                        workspace,
                        delayed,
                        title: held,
                    } if title == "Instance 2" => {
                        host.set_title(read, title);
                        host.action(Action::SelectWorkspace { id: *workspace })?;
                        if host.set_title(delayed.clone(), held.clone()) {
                            return Err("A delayed read survived a workspace switch.".into());
                        }
                        self.phase = Phase::Returned;
                    }
                    Phase::Returned if title == "Instance 1" => {
                        host.set_title(read, title);
                        self.restore(host, dir)?;
                        self.phase = Phase::Restored;
                    }
                    _ => {}
                }
            }
            Message::Shell(raw) if raw == "restored" && matches!(self.phase, Phase::Restored) => {
                if host.visible.is_some() || !host.views.is_empty() {
                    return Err("Restored placeholders unexpectedly navigated.".into());
                }
                println!(
                    "PASS: two live views, duplicate URL, delayed title rejected, SQLite identities and lazy restore"
                );
                return Ok(true);
            }
            other => host.handle(other),
        }
        Ok(false)
    }

    fn restore(&self, host: &mut Host, dir: &Path) -> Result<(), String> {
        let spaces = &host.session.spaces;
        if spaces.len() != 2
            || host.session.current != 0
            || host.views.len() != 2
            || spaces[0].tabs.len() != 1
            || spaces[1].tabs.len() != 2
            || spaces[0].selected != 0
            || spaces[1].selected != 1
            || spaces[0].tabs[0].id == spaces[1].tabs[1].id
            || spaces[0].tabs[0].title != "Instance 1"
            || spaces[1].tabs[1].title != "Instance 2"
            || spaces
                .iter()
                .any(|w| w.tabs[w.selected].address.as_deref() != Some(self.address.as_str()))
        {
            return Err("Live tabs did not retain separate ownership.".into());
        }
        let expected = host.session.book();
        host.shell("save")?;
        host.views.clear();
        host.controller.invalidate();
        drop(host.profile.take());
        let (profile, book) = Profile::open(dir)?;
        if book != expected {
            return Err("Saved identities or selections changed.".into());
        }
        host.profile = Some(profile);
        host.session = Session::from_book(book);
        host.render();
        let address = serde_json::json!(self.address);
        host.toolbar
            .evaluate_script(&format!(
                r#"
            if (!document.querySelector('main').hidden &&
                document.getElementById('address').value === {address} &&
                document.getElementById('tabs').childElementCount === 1)
                window.ipc.postMessage("restored");
        "#
            ))
            .map_err(|_| "Could not check the restored toolbar.")?;
        Ok(())
    }
}
