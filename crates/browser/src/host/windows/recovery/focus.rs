//! Verify the native shortcut through AppKit, the live projection and WebKit.

use super::{FAILED, Host, Message, Result, check_controls};
use rustriva_webkit_filter::accelerators::{dispatch_fixture_key, fixture_first_responder};
use std::time::{Duration, Instant};

const STAGE_LIMIT: Duration = Duration::from_secs(8);
const READ_INPUT: &str = r#"(() => {
    const input = document.querySelector('input');
    input?.focus();
    return !!input && document.hasFocus() && document.activeElement === input;
})()"#;
const READ_ADDRESS: &str = "document.hasFocus() && document.activeElement?.id === 'url'";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Projection {
    tab: u32,
    intent: u64,
    activation: u64,
}

impl Projection {
    fn read(host: &Host) -> Self {
        Self {
            tab: host.session.tab().id,
            intent: host.intent,
            activation: host.activation.current(),
        }
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Input(Option<Projection>),
    Shortcut(Projection),
    Address {
        projection: Projection,
        pending: bool,
    },
    Complete,
}

#[derive(Default)]
pub(in crate::host::windows) struct Probe {
    phase: Phase,
    deadline: Option<Instant>,
}

impl Probe {
    pub(super) fn begin(&mut self, host: &Host) -> Result {
        self.advance(Phase::Input(None));
        Self::schedule_tick(host)
    }

    fn advance(&mut self, phase: Phase) {
        self.phase = phase;
        self.deadline = Some(Instant::now() + STAGE_LIMIT);
    }

    fn schedule_tick(host: &Host) -> Result {
        host.toolbar
            .evaluate_script("setTimeout(()=>window.ipc.postMessage('focus-poll'),40)")
            .map_err(|_| FAILED.into())
    }

    fn poll(&mut self, host: &Host) -> Result {
        if matches!(self.phase, Phase::Idle | Phase::Complete) {
            return Ok(());
        }
        let current = Projection::read(host);
        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(match self.phase {
                Phase::Input(_) if !host.window.is_focused() => {
                    "AppKit fixture window did not become key."
                }
                Phase::Input(_) => "AppKit content input did not receive focus.",
                Phase::Shortcut(_) => "AppKit F6 did not reach the shortcut router.",
                Phase::Address { .. } if !fixture_first_responder(&host.toolbar) => {
                    "AppKit toolbar did not become first responder."
                }
                _ => "AppKit did not move focus into the address bar.",
            }
            .into());
        }
        match &mut self.phase {
            Phase::Input(pending) if pending.is_none() && host.window.is_focused() => {
                let view = host.views.get(&current.tab).ok_or(FAILED)?;
                if !fixture_first_responder(view) {
                    view.focus().map_err(|_| FAILED)?;
                }
                if fixture_first_responder(view) {
                    *pending = Some(current);
                    let route = host.proxy.clone();
                    view.evaluate_script_with_callback(READ_INPUT, move |result| {
                        let _ = route.send_event(Message::FixtureContentFocus(result == "true"));
                    })
                    .map_err(|_| FAILED)?;
                }
            }
            Phase::Address {
                projection,
                pending,
            } => {
                if *projection != current {
                    return Err("AppKit F6 lost its active projection.".into());
                }
                if !*pending && fixture_first_responder(&host.toolbar) {
                    *pending = true;
                    let route = host.proxy.clone();
                    let script = format!(
                        "state?.intent === '{}' && state.active === {} && {READ_ADDRESS}",
                        current.intent, current.tab
                    );
                    host.toolbar
                        .evaluate_script_with_callback(&script, move |result| {
                            let _ =
                                route.send_event(Message::FixtureToolbarFocus(result == "true"));
                        })
                        .map_err(|_| FAILED)?;
                }
            }
            _ => {}
        }
        Self::schedule_tick(host)
    }

    pub(super) fn step(&mut self, host: &Host, event: &Message, text: &str) -> Result<bool> {
        if text == "focus-poll" {
            self.poll(host)?;
            return Ok(true);
        }
        let current = Projection::read(host);
        match (&mut self.phase, event) {
            (Phase::Input(pending), Message::FixtureContentFocus(focused)) => {
                let observed = pending.take();
                let view = host.views.get(&current.tab).ok_or(FAILED)?;
                if *focused && observed == Some(current) && fixture_first_responder(view) {
                    // This is the only F6 dispatch. Wait for the real AppKit
                    // monitor and the normal host shortcut handler afterwards.
                    self.advance(Phase::Shortcut(current));
                    dispatch_fixture_key(view)?;
                }
            }
            (Phase::Shortcut(expected), Message::Shortcut(id, token, stamp, "address")) => {
                if *expected != current
                    || *id != expected.tab
                    || *stamp != expected.activation
                    || !host.accepts_shortcut(*id, token, *stamp)
                {
                    return Err("AppKit F6 lost its active projection.".into());
                }
                self.advance(Phase::Address {
                    projection: current,
                    pending: false,
                });
                return Ok(false);
            }
            (
                Phase::Address {
                    projection,
                    pending,
                },
                Message::FixtureToolbarFocus(focused),
            ) => {
                if *projection != current {
                    return Err("AppKit F6 lost its active projection.".into());
                }
                *pending = false;
                if *focused && fixture_first_responder(&host.toolbar) {
                    self.phase = Phase::Complete;
                    check_controls(host)?;
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
