use rustriva_core::WebAddress;
use rustriva_mcp::Transport;
use std::collections::BTreeSet;
use url::Url;

#[derive(Clone, Copy)]
pub enum Check {
    Toolbar,
    Desktop(u16),
    DailyModes(u16),
    DailyContent(u16),
    LiveWorkspaces(u16),
    Surfaces(u16),
    DesktopSeed(u16),
    Engine(u16),
    Import(u16),
    ImportRoutes(u16),
    Open(u16),
    Profiles { port: u16, visible: bool },
    Recovery(RecoveryCheck),
    Seed(u16),
}

#[derive(Clone, Copy)]
pub enum RecoveryCheck {
    Restore(u16),
    Startup,
    StartupStage {
        port: u16,
        language: StartupLanguage,
        stage: StartupStage,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartupLanguage {
    English,
    Italian,
}

impl StartupLanguage {
    pub const ALL: [Self; 2] = [Self::English, Self::Italian];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Italian => "it",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StartupStage {
    FirstRun,
    Dismissed,
    Restore,
    NewTab,
    ReopenNewTab,
}

impl StartupStage {
    pub const ALL: [Self; 5] = [
        Self::FirstRun,
        Self::Dismissed,
        Self::Restore,
        Self::NewTab,
        Self::ReopenNewTab,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::FirstRun => "first-run",
            Self::Dismissed => "dismissed",
            Self::Restore => "restore",
            Self::NewTab => "new-tab",
            Self::ReopenNewTab => "reopen-new-tab",
        }
    }
}

pub struct Options {
    pub external: Option<String>,
    pub profile: Option<u8>,
    pub check: Option<Check>,
    pub transport: Option<Transport>,
    pub hidden: bool,
    pub exit_on_stdin_close: bool,
    pub access: Access,
}

#[derive(Clone)]
pub enum Access {
    Regular,
    Agent(BTreeSet<String>),
}

pub fn address(raw: &str) -> Option<String> {
    if raw.len() > 4096 || !raw.split_once(':')?.1.starts_with("//") {
        return None;
    }
    let parsed = WebAddress::parse(raw)?;
    (parsed.as_str().len() <= 4096).then(|| parsed.as_str().to_owned())
}

pub fn origin(raw: &str) -> Option<String> {
    let url = Url::parse(&address(raw)?).ok()?;
    Some(url.origin().ascii_serialization())
}

impl Access {
    pub fn allows(&self, raw: &str) -> bool {
        let Some(site) = origin(raw) else {
            return false;
        };
        match self {
            Self::Regular => true,
            Self::Agent(origins) => origins.contains(&site),
        }
    }
}

impl Options {
    pub fn parse(args: Vec<String>) -> Result<Self, String> {
        let mut external = None;
        let profile = match args.as_slice() {
            [flag, id, open, url]
                if flag == "--profile" && matches!(id.as_str(), "1" | "2") && open == "--open" =>
            {
                external = Some(
                    crate::link_activation::address(url)
                        .ok_or("Expected one absolute HTTP(S) address without credentials.")?,
                );
                Some(if id == "1" { 1 } else { 2 })
            }
            [] => Some(1),
            [flag] if flag == "--private" => Some(0),
            [flag, id] if flag == "--profile" && matches!(id.as_str(), "1" | "2") => {
                Some(if id == "1" { 1 } else { 2 })
            }
            _ => None,
        };
        if profile.is_some() {
            return Ok(Self {
                profile,
                external,
                check: None,
                transport: None,
                hidden: false,
                exit_on_stdin_close: false,
                access: Access::Regular,
            });
        }
        let check = match args.as_slice() {
            [flag] if flag == "--check-shell" => Some(Check::Toolbar),
            [flag] if flag == "--check-startup" => Some(Check::Recovery(RecoveryCheck::Startup)),
            [flag, port, language, stage] if flag == "--check-startup-stage" => {
                let port = port
                    .parse()
                    .ok()
                    .filter(|n: &u16| *n != 0)
                    .ok_or("Expected a nonzero fixture port.")?;
                let language = StartupLanguage::ALL
                    .into_iter()
                    .find(|value| value.as_str() == language)
                    .ok_or("Expected a supported fixture language.")?;
                let stage = StartupStage::ALL
                    .into_iter()
                    .find(|value| value.as_str() == stage)
                    .ok_or("Expected a supported startup stage.")?;
                Some(Check::Recovery(RecoveryCheck::StartupStage {
                    port,
                    language,
                    stage,
                }))
            }
            [flag, port]
                if matches!(
                    flag.as_str(),
                    "--check-desktop"
                        | "--check-daily-modes"
                        | "--check-daily-content"
                        | "--check-live-workspaces"
                        | "--check-desktop-surfaces"
                        | "--check-desktop-seed"
                        | "--check-recovery"
                        | "--check-profiles"
                        | "--check-profiles-visible"
                        | "--check-open"
                        | "--check-recovery-seed"
                ) =>
            {
                let port = port
                    .parse()
                    .ok()
                    .filter(|n: &u16| *n != 0)
                    .ok_or("Expected a nonzero fixture port.")?;
                Some(match flag.as_str() {
                    "--check-desktop-seed" => Check::DesktopSeed(port),
                    "--check-desktop" => Check::Desktop(port),
                    "--check-daily-modes" => Check::DailyModes(port),
                    "--check-daily-content" => Check::DailyContent(port),
                    "--check-live-workspaces" => Check::LiveWorkspaces(port),
                    "--check-desktop-surfaces" => Check::Surfaces(port),
                    "--check-open" => Check::Open(port),
                    "--check-profiles" | "--check-profiles-visible" => Check::Profiles {
                        port,
                        visible: flag == "--check-profiles-visible",
                    },
                    "--check-recovery" => Check::Recovery(RecoveryCheck::Restore(port)),
                    _ => Check::Seed(port),
                })
            }
            [flag, port] if matches!(flag.as_str(), "--check-import" | "--check-import-routes") => {
                let port = port
                    .parse()
                    .ok()
                    .filter(|n: &u16| *n != 0)
                    .ok_or("Expected a nonzero fixture port.")?;
                Some(if flag == "--check-import-routes" {
                    Check::ImportRoutes(port)
                } else {
                    Check::Import(port)
                })
            }
            [flag, port] if flag == "--check-engine" => Some(Check::Engine(
                port.parse::<u16>()
                    .ok()
                    .filter(|n| *n > 0)
                    .ok_or("Expected a nonzero fixture port.")?,
            )),
            _ => None,
        };
        if let Some(check) = check {
            let mut sites = BTreeSet::new();
            if let Check::Engine(port) | Check::Import(port) | Check::ImportRoutes(port) = check {
                sites.insert(format!("http://127.0.0.1:{port}"));
            }
            return Ok(Self {
                profile,
                external,
                check: Some(check),
                transport: None,
                hidden: true,
                exit_on_stdin_close: false,
                access: Access::Agent(sites),
            });
        }
        let mut args = args.into_iter();
        let mut transport = None;
        let mut hidden = false;
        let mut exit_on_stdin_close = false;
        let mut sites = BTreeSet::new();
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--mcp" if transport.is_none() => transport = Some(Transport::Stdio),
                "--mcp-http" if transport.is_none() => {
                    let port = args
                        .next()
                        .and_then(|v| v.parse::<u16>().ok())
                        .filter(|p| *p != 0)
                        .ok_or("Expected a nonzero port.")?;
                    transport = Some(Transport::Http { port });
                }
                "--allow-origin" => {
                    let raw = args.next().ok_or("Missing origin.")?;
                    let site = origin(&raw).ok_or("Invalid HTTP(S) origin.")?;
                    if ![site.clone(), format!("{site}/")].contains(&raw) {
                        return Err(
                            "Supply a canonical origin with no path, query or fragment.".into()
                        );
                    }
                    sites.insert(site);
                }
                "--hidden" => hidden = true,
                "--exit-on-stdin-close" if !exit_on_stdin_close => exit_on_stdin_close = true,
                _ => return Err("Unknown or conflicting option. See --help.".into()),
            }
        }
        if exit_on_stdin_close && !(hidden && matches!(transport, Some(Transport::Http { .. }))) {
            return Err("Stdin shutdown requires --hidden and --mcp-http.".into());
        }
        let access = if transport.is_some() {
            Access::Agent(sites)
        } else if hidden || !sites.is_empty() {
            return Err("Agent options require --mcp or --mcp-http.".into());
        } else {
            Access::Regular
        };
        Ok(Self {
            profile,
            external,
            check: None,
            transport,
            hidden,
            exit_on_stdin_close,
            access,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &str) -> Result<Options, String> {
        Options::parse(args.split_whitespace().map(str::to_owned).collect())
    }

    #[test]
    fn external_launch_has_one_regular_owner_and_one_target() {
        for p in [1, 2] {
            let args = parse(&format!("--profile {p} --open https://example.com")).unwrap();
            assert_eq!(args.profile, Some(p));
            assert_eq!(args.external.as_deref(), Some("https://example.com/"));
            assert!(args.transport.is_none());
        }
        for args in [
            "--open https://example.com",
            "--private --open https://example.com",
            "--profile 1 --open https://example.com --mcp",
            "--profile 1 --open file:///test",
            "--profile 1 --open https://user:pass@example.com",
            "--profile 1 --open http://a/ http://b/",
            "--profile 3 --open http://a",
            "--check-desktop 0",
            "--check-desktop 20 --mcp",
        ] {
            assert!(parse(args).is_err());
        }
    }

    #[test]
    fn regular_and_private_modes_are_exclusive_with_automation_and_tests() {
        for (args, profile) in [
            ("", 1),
            ("--profile 1", 1),
            ("--profile 2", 2),
            ("--private", 0),
        ] {
            assert_eq!(parse(args).unwrap().profile, Some(profile));
        }
        for invalid in [
            "--private --mcp",
            "--mcp --profile 1",
            "--profile 0",
            "--profile 3",
            "--profile ../other",
            "--check-open 0",
            "--check-profiles 0",
            "--check-recovery 0",
            "--private --check-open 20",
            "--check-recovery 20 --mcp",
            "--mcp --check-profiles 20",
        ] {
            assert!(parse(invalid).is_err());
        }
    }

    #[test]
    fn only_explicit_sessions_can_be_automated() {
        let normal = parse("").unwrap();
        assert!(normal.transport.is_none() && !normal.hidden);
        assert!(normal.access.allows("https://example.org/"));
        assert!(!normal.access.allows("file:///private"));
        assert!(
            !parse("--mcp")
                .unwrap()
                .access
                .allows("https://example.org/")
        );
        for bad in [
            "--hidden",
            "--mcp-http 0",
            "--mcp --mcp-http 9000",
            "--allow-origin https://example.org",
            "--mcp --allow-origin https://example.org/path",
            "--mcp --allow-origin https://a:b@example.org",
            "--mcp --allow-origin *",
        ] {
            assert!(parse(bad).is_err());
        }
    }

    #[test]
    fn stdin_shutdown_is_opt_in_for_supervised_http_only() {
        assert!(
            parse("--hidden --mcp-http 4000 --exit-on-stdin-close")
                .unwrap()
                .exit_on_stdin_close
        );
        assert!(
            !parse("--hidden --mcp-http 4000")
                .unwrap()
                .exit_on_stdin_close
        );
        for invalid in [
            "--exit-on-stdin-close",
            "--mcp --hidden --exit-on-stdin-close",
            "--mcp-http 4000 --exit-on-stdin-close",
        ] {
            assert!(parse(invalid).is_err());
        }
    }

    #[test]
    fn native_checks_accept_only_a_loopback_fixture_and_no_transport() {
        let options = parse("--check-engine 8123").unwrap();
        assert!(options.hidden && options.transport.is_none());
        assert!(options.access.allows("http://127.0.0.1:8123/duplicate"));
        assert!(!options.access.allows("https://example.org/"));
        let routes = parse("--check-import-routes 8123").unwrap();
        assert!(routes.hidden && routes.profile.is_none() && routes.transport.is_none());
        assert!(matches!(routes.check, Some(Check::ImportRoutes(8123))));
        assert!(routes.access.allows("http://127.0.0.1:8123/"));
        assert!(!routes.access.allows("https://example.org/"));
        for bad in [
            "--check-import 0",
            "--check-import 80 --mcp",
            "--check-import-routes 0",
            "--check-import-routes 80 --mcp",
            "--check-engine 0",
            "--check-engine https://example.org",
            "--check-engine 80 --mcp",
            "--check-shell --mcp",
        ] {
            assert!(parse(bad).is_err());
        }
    }

    #[test]
    fn startup_checks_take_only_fixed_synthetic_inputs() {
        let suite = parse("--check-startup").unwrap();
        assert!(matches!(
            suite.check,
            Some(Check::Recovery(RecoveryCheck::Startup))
        ));
        assert!(suite.profile.is_none() && suite.transport.is_none());
        let stage = parse("--check-startup-stage 8123 it new-tab").unwrap();
        assert!(matches!(
            stage.check,
            Some(Check::Recovery(RecoveryCheck::StartupStage {
                port: 8123,
                language: StartupLanguage::Italian,
                stage: StartupStage::NewTab,
            }))
        ));
        for bad in [
            "--check-startup --mcp",
            "--profile 1 --check-startup",
            "--check-startup-stage 0 it first-run",
            "--check-startup-stage 8123 de first-run",
            "--check-startup-stage 8123 en path",
            "--check-startup-stage 8123 en first-run path",
        ] {
            assert!(parse(bad).is_err());
        }
    }

    #[test]
    fn access_is_scoped_to_scheme_host_and_port() {
        let access = parse("--mcp --hidden --allow-origin https://example.org/ --allow-origin http://127.0.0.1:8123").unwrap().access;
        assert!(access.allows("https://example.org:443/test?p=1"));
        assert!(access.allows("http://127.0.0.1:8123/test"));
        for denied in [
            "http://example.org",
            "https://example.org.evil.test",
            "https://bad@example.org",
            "https://example.org:8443",
            "http://localhost:8123",
            "javascript:alert(1)",
            "data:text/html,hi",
            "https:example.org",
            "file:///test",
        ] {
            assert!(!access.allows(denied));
        }
    }
}
