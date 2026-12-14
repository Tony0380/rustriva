use rustriva_identity::Audience::{EntraWorkOrSchool as WORK, PersonalMicrosoft as MSA};
use rustriva_identity::provisioning::{Blocker::*, MAX_BYTES, assess};
use std::io::Write;
use std::process::{Command, Stdio};

const PLAN: &str = "\
appId=11111111-2222-4333-8444-555555555555
approvedClientId=11111111-2222-4333-8444-555555555555
clientId=11111111-2222-4333-8444-555555555555
signInAudience=AzureADandPersonalMicrosoftAccount
publicClient.redirectUri=http://localhost
redirectUri=http://localhost
interactiveRoute=system-browser
responseType=code
codeChallengeMethod=S256
scope=openid
personalTest=approved
entraTest=approved
personalAuthority=https://login.microsoftonline.com/consumers
approvedTenantId=aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee
entraAuthority=https://login.microsoftonline.com/aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee
platform=windows
profileVault=credential-manager
";

#[test]
fn both_platforms_require_every_declaration_exactly_once() {
    let mac = PLAN
        .replace("windows", "macos")
        .replace("credential-manager", "keychain");
    for plan in [PLAN, &mac] {
        assert_eq!(assess(plan), Ok(()));
        assert_eq!(assess(&plan.replace('\n', "\r\n")), Ok(()));
        for line in plan.lines() {
            let omitted = plan.replace(&format!("{line}\n"), "");
            assert!(assess(&omitted).is_err(), "omitting {line} passed");
            assert_eq!(assess(&format!("{plan}{line}")), Err(vec![InvalidInput]));
        }
    }
}

#[test]
fn registered_authorized_and_requested_configuration_must_match() {
    for (from, to, reason) in [
        ("appId=1", "appId=x", Registration),
        (
            "approvedClientId=1",
            "approvedClientId=2",
            ClientAuthorization,
        ),
        ("clientId=1", "clientId=2", ClientMismatch),
        (
            "AzureADandPersonalMicrosoftAccount",
            "AzureADMultipleOrgs",
            AccountTypes,
        ),
        (
            "publicClient.redirectUri=http://localhost",
            "publicClient.redirectUri=http://localhost.example",
            PublicClientRedirect,
        ),
        (
            "redirectUri=http://localhost",
            "redirectUri=http://localhost:8888?next=1",
            RedirectMismatch,
        ),
        ("system-browser", "embedded", AuthenticationRoute),
        (
            "responseType=code",
            "responseType=token",
            AuthorizationCodePkce,
        ),
        ("S256", "plain", AuthorizationCodePkce),
        ("openid", "openid offline_access", IdentityOnlyScope),
        (
            "personalTest=approved",
            "personalTest=denied",
            TestIdentity(MSA),
        ),
        (
            "entraTest=approved",
            "entraTest=pending",
            TestIdentity(WORK),
        ),
        ("consumers", "common", Authority(MSA)),
        ("com/aaaaaaaa", "com/baaaaaaa", Authority(WORK)),
        (
            "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
            "9188040d-6c67-4c5b-b112-36a304b66dad",
            TestTenant,
        ),
        ("credential-manager", "keychain", PlatformVault),
        ("credential-manager", "shared", PlatformVault),
        ("windows", "linux", PlatformVault),
    ] {
        let errors = assess(&PLAN.replace(from, to)).unwrap_err();
        assert!(errors.contains(&reason), "{reason:?}");
    }
    for malformed in [
        "",
        "00000000-0000-0000-0000-000000000000",
        "11111111_2222-4333-8444-555555555555",
    ] {
        let errors =
            assess(&PLAN.replace("11111111-2222-4333-8444-555555555555", malformed)).unwrap_err();
        assert!(errors.contains(&Registration));
    }
}

fn run(args: &[&str], input: &[u8], code: i32) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_identity-readiness"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(code));
    let report = String::from_utf8(output.stdout).unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    if code != 2 {
        assert!(error.is_empty());
    }
    for private in [
        "canary",
        "11111111",
        "aaaaaaaa",
        "localhost",
        "login.microsoftonline.com",
    ] {
        assert!(!report.contains(private) && !error.contains(private));
    }
    report
}

#[test]
fn missing_provisioning_reports_every_blocker_without_discovery() {
    let expected = [
        "offline only | live sign-in unverified | Edge Sync blocked",
        "blocked Registration",
        "blocked ClientAuthorization",
        "blocked ClientMismatch",
        "blocked AccountTypes",
        "blocked PublicClientRedirect",
        "blocked RedirectMismatch",
        "blocked AuthenticationRoute",
        "blocked AuthorizationCodePkce",
        "blocked IdentityOnlyScope",
        "blocked TestIdentity(PersonalMicrosoft)",
        "blocked TestIdentity(EntraWorkOrSchool)",
        "blocked Authority(PersonalMicrosoft)",
        "blocked TestTenant",
        "blocked Authority(EntraWorkOrSchool)",
        "blocked PlatformVault",
    ];
    for args in [&[][..], &["--stdin"]] {
        let report = run(args, b"", 1);
        assert_eq!(report.lines().collect::<Vec<_>>(), expected);
    }
}

#[test]
fn cli_is_explicit_bounded_and_never_promotes_declared_evidence_to_live() {
    let stdin = &["--stdin"];
    let report = run(stdin, PLAN.as_bytes(), 0);
    assert!(report.contains("live sign-in unverified"));
    assert!(report.contains("Edge Sync blocked"));
    assert!(report.contains("declarations consistent"));
    run(stdin, PLAN.replace("openid", "canary").as_bytes(), 1);
    run(stdin, format!("{PLAN}unknown=canary").as_bytes(), 2);
    run(stdin, b"canary\xff", 2);
    run(stdin, &vec![b'a'; MAX_BYTES + 1], 2);
    run(&["canary"], b"", 2);
}
