use rustriva_trust::policy::{
    Context::{Agent, Private, Regular},
    Contrast, DailyKey,
    Denial::{Disabled, Managed, NonRegular, Unsupported},
    Operation::{self, *},
    Policy, PolicyError, SearchProvider, Startup,
};
use std::{env, ffi::OsStr, process};

const RESTRICTIONS: [(&str, Operation); 4] = [
    ("external=deny", External),
    ("favorites=deny", Favorites),
    ("imports=deny", Imports),
    ("permissions=deny", WebPermission),
];

const DAILY_OVERRIDES: [(&str, DailyKey, &str); 5] = [
    ("compact=false", DailyKey::Compact, "compact"),
    ("startup=new-tab", DailyKey::Startup, "startup"),
    ("zoom=150", DailyKey::Zoom, "zoom"),
    ("contrast=normal", DailyKey::Contrast, "contrast"),
    ("search=duckduckgo", DailyKey::Search, "search"),
];

const DAILY_RESTRICTIONS: [(&str, Operation); 5] = [
    ("onboarding=deny", Onboarding),
    ("default=deny", DefaultBrowser),
    ("imports=deny", Imports),
    ("downloads=deny", Downloads),
    ("updates=deny", Updates),
];

#[test]
fn every_policy_preserves_context_and_capability_boundaries() {
    for mask in 0..16 {
        for compact in [None, Some(false), Some(true)] {
            let mut fields = Vec::new();
            for (index, (field, _)) in RESTRICTIONS.iter().enumerate() {
                if mask & (1 << index) != 0 {
                    fields.push(*field);
                }
            }
            if let Some(value) = compact {
                fields.push(if value {
                    "compact=true"
                } else {
                    "compact=false"
                });
            }
            let policy = if fields.is_empty() {
                Policy::default()
            } else {
                let parsed = fields.join(",").parse::<Policy>().unwrap();
                fields.reverse();
                assert_eq!(fields.join(",").parse(), Ok(parsed));
                parsed
            };
            assert_eq!(policy.managed(), !fields.is_empty());
            assert_eq!(policy.compact(), compact);
            assert_eq!(policy.external(), mask & 1 == 0);
            assert_eq!(policy.favorites(), mask & 2 == 0);
            assert_eq!(policy.imports(), mask & 4 == 0);
            assert!(!policy.permissions());

            for (index, (_, operation)) in RESTRICTIONS.into_iter().enumerate() {
                let expected = if mask & (1 << index) != 0 {
                    Err(Managed)
                } else if operation == WebPermission {
                    Err(Unsupported)
                } else {
                    Ok(())
                };
                assert_eq!(policy.check(Regular, operation), expected);
                for context in [Private, Agent] {
                    assert_eq!(policy.check(context, operation), Err(NonRegular));
                }
            }
            for operation in [CredentialSave, CredentialFill, CredentialSync, PersonalData] {
                assert_eq!(policy.check(Regular, operation), Err(Unsupported));
                for context in [Private, Agent] {
                    assert_eq!(policy.check(context, operation), Err(NonRegular));
                }
            }
        }
    }
}

#[test]
fn daily_grammar_accepts_exact_typed_values_in_any_order() {
    let mut fields = RESTRICTIONS.map(|(directive, _)| directive).to_vec();
    fields.extend(DAILY_OVERRIDES.map(|(directive, _, _)| directive));
    fields.extend(
        DAILY_RESTRICTIONS
            .into_iter()
            .filter(|&(_, operation)| operation != Imports)
            .map(|(directive, _)| directive),
    );
    let policy = fields.join(",").parse::<Policy>().unwrap();
    fields.reverse();
    assert_eq!(fields.join(",").parse(), Ok(policy));
    assert_eq!(policy.startup(), Some(Startup::NewTab));
    assert_eq!(policy.zoom(), Some(150));
    assert_eq!(policy.contrast(), Some(Contrast::Normal));
    assert_eq!(policy.search(), Some(SearchProvider::DuckDuckGo));
    assert_eq!(policy.compact(), Some(false));

    for (directive, key, name) in DAILY_OVERRIDES {
        let policy = directive.parse::<Policy>().unwrap();
        assert!(policy.managed());
        assert_eq!(key.as_str(), name);
        for (_, other, _) in DAILY_OVERRIDES {
            assert_eq!(policy.is_managed(other), key == other);
        }
    }
    for zoom in [80, 90, 100, 110, 125, 150] {
        assert_eq!(
            format!("zoom={zoom}").parse::<Policy>().unwrap().zoom(),
            Some(zoom)
        );
    }
    let alternate = "startup=restore,contrast=high,search=bing"
        .parse::<Policy>()
        .unwrap();
    assert_eq!(alternate.startup(), Some(Startup::Restore));
    assert_eq!(alternate.contrast(), Some(Contrast::High));
    assert_eq!(alternate.search(), Some(SearchProvider::Bing));
}

#[test]
fn daily_context_wins_before_managed_restrictions() {
    let unmanaged = Policy::default();
    assert_eq!(unmanaged.check(Regular, DailySettings), Ok(()));
    for (directive, operation) in DAILY_RESTRICTIONS
        .into_iter()
        .chain(DAILY_OVERRIDES.map(|(directive, key, _)| (directive, SetDaily(key))))
    {
        let managed = directive.parse::<Policy>().unwrap();
        assert!(managed.managed());
        assert_eq!(unmanaged.check(Regular, operation), Ok(()));
        assert_eq!(managed.check(Regular, operation), Err(Managed));
        assert_eq!(managed.check(Regular, DailySettings), Ok(()));
        for context in [Private, Agent] {
            for policy in [managed, unmanaged] {
                assert_eq!(policy.check(context, operation), Err(NonRegular));
                assert_eq!(policy.check(context, DailySettings), Err(NonRegular));
            }
        }
    }
}

#[test]
fn search_resolves_only_the_effective_provider_in_regular_context() {
    use SearchProvider::{Bing, DuckDuckGo, Off};
    for (policy, order) in [
        (Policy::default(), [Err(Disabled), Ok(DuckDuckGo), Ok(Bing)]),
        ("search=off".parse().unwrap(), [Err(Managed); 3]),
        ("search=duckduckgo".parse().unwrap(), [Ok(DuckDuckGo); 3]),
        ("search=bing".parse().unwrap(), [Ok(Bing); 3]),
    ] {
        for (saved, expected) in [Off, DuckDuckGo, Bing].into_iter().zip(order) {
            assert_eq!(policy.effective_search(Regular, saved), expected);
            for context in [Private, Agent] {
                assert_eq!(policy.effective_search(context, saved), Err(NonRegular));
            }
        }
    }
}

#[test]
fn managed_projection_keeps_each_profiles_saved_choices() {
    let first = (Startup::Restore, 125, Contrast::High, SearchProvider::Bing);
    let second = (Startup::NewTab, 90, Contrast::Normal, SearchProvider::Off);
    let managed = "startup=new-tab,contrast=normal,search=duckduckgo"
        .parse::<Policy>()
        .unwrap();
    let project = |policy: Policy, (startup, zoom, contrast, search)| {
        (
            policy.startup().unwrap_or(startup),
            policy.zoom().unwrap_or(zoom),
            policy.contrast().unwrap_or(contrast),
            policy.search().unwrap_or(search),
        )
    };
    assert_eq!(
        project(managed, first),
        (
            Startup::NewTab,
            125,
            Contrast::Normal,
            SearchProvider::DuckDuckGo
        )
    );
    assert_eq!(
        project(managed, second),
        (
            Startup::NewTab,
            90,
            Contrast::Normal,
            SearchProvider::DuckDuckGo
        )
    );
    assert_eq!(project(Policy::default(), first), first);
    assert_eq!(project(Policy::default(), second), second);
}

#[test]
fn invalid_or_ambiguous_values_reject_the_whole_policy() {
    for input in [
        "",
        ",",
        "external=deny,",
        ",imports=deny",
        "external=deny,,favorites=deny",
        "favorites=deny, imports=deny",
        "external=deny\n",
        "compact=TRUE",
        "compact=1",
        "compact=true,compact=false",
        "compact=false,compact=false",
        "imports=deny,compact=true,imports=deny",
        "favorites=deny,favorites=deny",
        "external=deny,external=deny",
        "permissions=deny,permissions=deny",
        "permissions=allow",
        "favorites=allow",
        "external=allow",
        "imports=allow",
        "imports=deny,credentials=allow",
        "credential_save=allow",
        "credential_fill=allow",
        "credential_sync=allow",
        "personal_data=allow",
        "unknown=deny",
        "external=deny\0",
        "startup=off",
        "startup=restore,startup=new-tab",
        "zoom=79",
        "zoom=120",
        "zoom=150%",
        "zoom=080",
        "zoom=+80",
        "zoom=80,zoom=90",
        "contrast=true",
        "contrast=high,contrast=high",
        "search=https://example.test/",
        "search=Bing",
        "search=off,search=bing",
        "onboarding=true",
        "onboarding=deny,onboarding=deny",
        "default=allow",
        "default=deny,default=deny",
        "downloads=allow",
        "downloads=deny,downloads=deny",
        "updates=allow",
        "updates=deny,updates=deny",
        "compact=truë",
        "external=deny，favorites=deny",
    ] {
        assert_eq!(input.parse::<Policy>(), Err(PolicyError));
    }
    assert!("a".repeat(4096).parse::<Policy>().is_err());
}

#[test]
fn daily_errors_have_fixed_codes() {
    assert_eq!(PolicyError.code(), "invalid_policy");
    assert_eq!(NonRegular.code(), "non_regular");
    assert_eq!(Managed.code(), "managed");
    assert_eq!(Disabled.code(), "disabled");
    assert_eq!(Unsupported.code(), "unsupported");
}

#[test]
fn launch_environment_distinguishes_absence_from_malformed_input() {
    const CHILD: &str = "RUSTRIVA_TEST_POLICY_CHILD";
    const DAILY: &str = "startup=restore,zoom=125,contrast=high,search=off,updates=deny";
    if env::var_os(CHILD).is_some() {
        let result = Policy::from_environment();
        let status = match result {
            Ok(policy) if policy == Policy::default() => 70,
            Ok(policy) if policy == "external=deny,compact=false".parse().unwrap() => 71,
            Ok(policy) if policy == DAILY.parse().unwrap() => 73,
            Err(error) => {
                eprintln!("{error}");
                println!("{error:?}");
                72
            }
            _ => panic!("unexpected policy"),
        };
        process::exit(status);
    }

    // Keep the test runner's environment unchanged during parallel tests.
    let launch = |value: Option<&OsStr>, expected| {
        let mut command = process::Command::new(env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "launch_environment_distinguishes_absence_from_malformed_input",
                "--nocapture",
            ])
            .env_clear()
            .env(CHILD, "1");
        if let Some(value) = value {
            command.env("RUSTRIVA_MANAGED_POLICY", value);
        }
        let output = command.output().unwrap();
        assert_eq!(output.status.code(), Some(expected));
        if expected == 72 {
            assert!(String::from_utf8_lossy(&output.stdout).contains("PolicyError"));
            assert!(
                String::from_utf8_lossy(&output.stderr)
                    .contains("Invalid RUSTRIVA_MANAGED_POLICY.")
            );
            for stream in [output.stdout, output.stderr] {
                assert!(!String::from_utf8_lossy(&stream).contains("policy-canary"));
            }
        }
    };
    launch(None, 70);
    launch(Some(OsStr::new("external=deny,compact=false")), 71);
    launch(Some(OsStr::new(DAILY)), 73);
    launch(Some(OsStr::new("")), 72);
    launch(Some(OsStr::new("imports=deny,policy-canary")), 72);
    launch(Some(OsStr::new("search=policy-canary")), 72);
    #[cfg(windows)]
    {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        launch(Some(&OsString::from_wide(&[0xd800])), 72);
    }
    #[cfg(unix)]
    {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        launch(Some(&OsString::from_vec(vec![0xff])), 72);
    }
}
