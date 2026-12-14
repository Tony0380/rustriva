use rustriva_trust::policy::{
    Context::{Agent, Private, Regular},
    Denial::{Managed, NonRegular, Unsupported},
    Operation::{self, *},
    Policy, PolicyError,
};
use std::{env, ffi::OsStr, process};

const RESTRICTIONS: [(&str, Operation); 4] = [
    ("external=deny", External),
    ("favorites=deny", Favorites),
    ("imports=deny", Imports),
    ("permissions=deny", WebPermission),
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
        "compact=truë",
        "external=deny，favorites=deny",
    ] {
        assert_eq!(input.parse::<Policy>(), Err(PolicyError));
    }
    assert!("a".repeat(4096).parse::<Policy>().is_err());
}

#[test]
fn launch_environment_distinguishes_absence_from_malformed_input() {
    const CHILD: &str = "RUSTRIVA_TEST_POLICY_CHILD";
    if env::var_os(CHILD).is_some() {
        let result = Policy::from_environment();
        let status = match result {
            Ok(policy) if policy == Policy::default() => 70,
            Ok(policy) if policy == "external=deny,compact=false".parse().unwrap() => 71,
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
    launch(Some(OsStr::new("")), 72);
    launch(Some(OsStr::new("imports=deny,policy-canary")), 72);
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
