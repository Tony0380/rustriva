//! Check real toolbar policy and disposable private routing without navigation.
use super::*;
use rustriva_store::daily_preferences::{Search, Startup};

const POLICY: &str = concat!(
    "startup=restore,zoom=125,contrast=high,search=off,compact=true,",
    "onboarding=deny,default=deny,downloads=deny,imports=deny,favorites=deny",
);

enum Phase {
    RegularReady,
    Regular(u64),
    PrivateReady(u64),
    Private(u64),
    Done,
}

pub(in crate::host::windows) struct Probe {
    phase: Phase,
}

pub(in crate::host) fn daily_modes(port: u16) -> Result {
    let dir = scratch()?;
    let owner = Role::Regular(1).profile()?;
    let saved = DailyPreferences {
        startup: Startup::NewTab,
        zoom: 80,
        search: Search::Bing,
        ..DailyPreferences::default()
    }
    .save(dir.path(), owner)
    .map_err(crate::controller::problem)?;
    let mut test = Scenario::DailyModes {
        port,
        policy: POLICY.parse().map_err(|_| FAILED)?,
        probe: Probe {
            phase: Phase::RegularReady,
        },
    };
    let result = super::super::run(dir.path().to_owned(), 1, &mut test);
    let readback = DailyPreferences::load(dir.path(), owner).map_err(crate::controller::problem);
    privacy::remove(dir.path())?;
    result?;
    test.finish()?;
    if readback? != saved {
        return Err("Managed policy changed the saved daily preferences.".into());
    }
    println!("PASS: managed and private daily modes in EN and IT");
    Ok(())
}

impl Probe {
    pub(super) fn done(&self) -> bool {
        matches!(self.phase, Phase::Done)
    }

    pub(super) fn step(
        &mut self,
        browser: &mut Browser,
        target: &Target,
        key: u64,
        text: &str,
    ) -> Result<Option<bool>> {
        if let Some(stage) = text.strip_prefix("daily-modes-error:") {
            let stage = match stage {
                "managed-en" => "managed-en",
                "managed-it" => "managed-it",
                "private-en" => "private-en",
                "private-it" => "private-it",
                _ => return Err(FAILED.into()),
            };
            return Err(format!("Daily modes check failed. stage={stage}"));
        }
        match (&self.phase, text) {
            (Phase::RegularReady, "ready") => {
                start(browser.host_mut(key)?, Role::Regular(1))?;
                self.phase = Phase::Regular(key);
                Ok(Some(false))
            }
            (Phase::Regular(expected), "daily-modes-ok") if key == *expected => {
                let host = browser.host_mut(key)?;
                if host.daily_open || !host.views.is_empty() || host.session.language != "en" {
                    return Err(FAILED.into());
                }
                let private = browser.temporary_window(target, Role::Private, "en", None)?;
                self.phase = Phase::PrivateReady(private);
                Ok(Some(false))
            }
            (Phase::PrivateReady(expected), "ready") if key == *expected => {
                start(browser.host_mut(key)?, Role::Private)?;
                self.phase = Phase::Private(key);
                Ok(Some(false))
            }
            (Phase::Private(expected), "daily-modes-ok") if key == *expected => {
                let host = browser.host_mut(key)?;
                if host.daily_open || !host.views.is_empty() || host.session.language != "en" {
                    return Err(FAILED.into());
                }
                self.phase = Phase::Done;
                Ok(Some(true))
            }
            _ => Ok(None),
        }
    }
}

fn start(host: &mut Host, role: Role) -> Result {
    if host.role != role || !host.disposable || !host.views.is_empty() {
        return Err(FAILED.into());
    }
    host.send_state()?;
    host.toolbar
        .evaluate_script(include_str!("../../../check-daily-modes.js"))
        .map_err(|_| FAILED.into())
}
