use super::{Browser, FAILED, Host, Result, Role};
use crate::{
    daily::{Command, View},
    daily_default,
};
use rustriva_store::daily_preferences::DailyPreferences;
use rustriva_trust::policy::{Context, Operation};

impl Browser {
    pub(super) fn daily_view(&self, profile: u8) -> Result<View> {
        let group = self.profiles.get(&profile).ok_or(FAILED)?;
        Ok(View::from_preferences(
            self.policy,
            group.daily.as_ref(),
            self.test_port.is_none() && !self.policy.managed() && daily_default::available(),
        ))
    }

    pub(super) fn daily_command(&mut self, key: u64, profile: u8, command: Command) -> Result {
        let host = self.hosts.get(&key).ok_or(FAILED)?;
        if host.role != Role::Regular(profile) {
            return Err(FAILED.into());
        }
        if command == Command::Close {
            self.cancel_text_save(key);
            return self.host_mut(key)?.close_daily();
        }
        if host.persistence != "applied"
            || (host.dialog() && !host.daily_open)
            || self
                .policy
                .check(Context::Regular, Operation::DailySettings)
                .is_err()
        {
            if host.daily_open {
                host.show_daily(Some("denied"))?;
            }
            return Ok(());
        }
        match command {
            Command::Open => {
                let host = self.host_mut(key)?;
                host.daily_open = true;
                host.layout();
                let _ = host.toolbar.focus();
                host.show_daily(None)
            }
            Command::DefaultApps if host.daily_open => {
                let available = host.window.is_visible()
                    && host.is_foreground_window()
                    && host
                        .daily
                        .as_ref()
                        .is_some_and(|view| view.default_available)
                    && self.profiles[&profile].control.active() == host.window_id;
                let error = if !available {
                    Some("denied")
                } else {
                    daily_default::open_settings().err().map(|_| "unsupported")
                };
                host.show_daily(error)
            }
            Command::Finish => {
                let allowed = host
                    .daily
                    .as_ref()
                    .is_some_and(|view| view.onboarding_available)
                    && self
                        .policy
                        .check(Context::Regular, Operation::Onboarding)
                        .is_ok();
                if !allowed {
                    return if host.daily_open {
                        host.show_daily(Some("denied"))
                    } else {
                        Ok(())
                    };
                }
                self.change_daily(key, profile, |value| value.completed = true)?;
                Ok(())
            }
            Command::Set(setting) if host.daily_open => {
                if self
                    .policy
                    .check(Context::Regular, Operation::SetDaily(setting.key()))
                    .is_err()
                {
                    return host.show_daily(Some("denied"));
                }
                self.change_daily(key, profile, |value| setting.apply(value))
            }
            _ => Ok(()),
        }
    }

    fn change_daily(
        &mut self,
        key: u64,
        profile: u8,
        alter: impl FnOnce(&mut DailyPreferences),
    ) -> Result {
        let owner = Role::Regular(profile).profile()?;
        let group = self.profiles.get_mut(&profile).ok_or(FAILED)?;
        let Some(current) = &group.daily else {
            return self.hosts[&key].show_daily(Some("save"));
        };
        let mut next = *current;
        alter(&mut next);
        let mut failed = false;
        if &next != current {
            match next.save(&group.directory, owner) {
                Ok(saved) => group.daily = Some(saved),
                Err(_) => {
                    // Report that the requested write needs review. Adopt the
                    // verified on-disk revision rather than retrying stale input.
                    group.daily = DailyPreferences::load(&group.directory, owner).ok();
                    failed = true;
                }
            }
        }
        let view = self.daily_view(profile)?;
        for (&candidate, host) in &mut self.hosts {
            if host.role != Role::Regular(profile) {
                continue;
            }
            let mut error = (failed && candidate == key).then_some("save");
            if host.daily.as_ref() != Some(&view) {
                let zoom_changed = host.daily.as_ref().is_none_or(|old| old.zoom != view.zoom);
                if zoom_changed {
                    let factor = f64::from(view.zoom) / 100.0;
                    for content in host.views.values() {
                        if content.zoom(factor).is_err() {
                            error = Some("unsupported");
                        }
                    }
                }
                host.daily = Some(view.clone());
                host.intent = host.intent.checked_add(1).ok_or(FAILED)?;
                host.activation.invalidate();
                host.send_state()?;
            }
            if host.daily_open {
                host.show_daily(error)?;
            } else if error.is_some() {
                host.notice("saveError");
            }
        }
        Ok(())
    }
}

impl Host {
    pub(super) fn show_daily(&self, error: Option<&'static str>) -> Result {
        if self.daily_open {
            let mut view = self.daily.clone().ok_or(FAILED)?;
            view.error = error.or(view.error);
            let mut json = serde_json::to_value(&view).map_err(|_| FAILED)?;
            json["textSaveAvailable"] = serde_json::Value::Bool(self.text_save_source().is_some());
            self.toolbar
                .evaluate_script(&format!("window.renderDailySettings?.({json})"))
                .map_err(|_| FAILED)?;
        }
        Ok(())
    }

    pub(super) fn close_daily(&mut self) -> Result {
        if self.daily_open {
            self.daily_open = false;
            self.layout();
            self.toolbar
                .evaluate_script("window.renderDailySettings?.(null)")
                .map_err(|_| FAILED)?;
        }
        Ok(())
    }
}
