//! ID-02 preflight for one proposed system-browser trial on one platform.
//! The caller supplies a minimal, non-secret projection of the registration,
//! approved test plan and client configuration. No verdict grants access.

use crate::Audience;
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 4096;
const CONSUMERS: &str = "9188040d-6c67-4c5b-b112-36a304b66dad";
const AUTHORITY: &str = "https://login.microsoftonline.com/";
const REDIRECT: &str = "http://localhost";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Blocker {
    InvalidInput,
    Registration,
    ClientAuthorization,
    ClientMismatch,
    AccountTypes,
    PublicClientRedirect,
    RedirectMismatch,
    AuthenticationRoute,
    AuthorizationCodePkce,
    IdentityOnlyScope,
    TestIdentity(Audience),
    Authority(Audience),
    TestTenant,
    PlatformVault,
}

fn guid(value: &str) -> bool {
    value.len() == 36
        && value != "00000000-0000-0000-0000-000000000000"
        && value.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

/// Check the declared prerequisites only. Unknown and duplicate fields are
/// errors. Return fixed codes, never an input value or a partially parsed plan.
pub fn assess(input: &str) -> Result<(), Vec<Blocker>> {
    use Audience::{EntraWorkOrSchool as WORK, PersonalMicrosoft as MSA};
    use Blocker::*;

    if input.len() > MAX_BYTES || !input.is_ascii() {
        return Err(vec![InvalidInput]);
    }
    let mut fields = BTreeMap::new();
    for line in input.lines() {
        let Some((key, value)) = line.split_once('=') else {
            return Err(vec![InvalidInput]);
        };
        if fields.insert(key, value).is_some() {
            return Err(vec![InvalidInput]);
        }
    }
    let mut take = |key| fields.remove(key).unwrap_or_default();
    let mut blockers = Vec::new();
    let mut require = |ok: bool, blocker| {
        if !ok {
            blockers.push(blocker);
        }
    };

    let app = take("appId");
    let approved = take("approvedClientId");
    let client = take("clientId");
    require(guid(app), Registration);
    require(
        guid(approved) && approved.eq_ignore_ascii_case(app),
        ClientAuthorization,
    );
    require(
        guid(client) && client.eq_ignore_ascii_case(app),
        ClientMismatch,
    );
    require(
        take("signInAudience") == "AzureADandPersonalMicrosoftAccount",
        AccountTypes,
    );
    require(
        take("publicClient.redirectUri") == REDIRECT,
        PublicClientRedirect,
    );
    require(take("redirectUri") == REDIRECT, RedirectMismatch);
    require(
        take("interactiveRoute") == "system-browser",
        AuthenticationRoute,
    );
    let response = take("responseType");
    let challenge = take("codeChallengeMethod");
    require(
        response == "code" && challenge == "S256",
        AuthorizationCodePkce,
    );
    require(take("scope") == "openid", IdentityOnlyScope);

    require(take("personalTest") == "approved", TestIdentity(MSA));
    require(take("entraTest") == "approved", TestIdentity(WORK));
    require(
        take("personalAuthority").strip_prefix(AUTHORITY) == Some("consumers"),
        Authority(MSA),
    );
    let tenant = take("approvedTenantId");
    require(
        guid(tenant) && !tenant.eq_ignore_ascii_case(CONSUMERS),
        TestTenant,
    );
    require(
        take("entraAuthority")
            .strip_prefix(AUTHORITY)
            .is_some_and(|id| guid(id) && id.eq_ignore_ascii_case(tenant)),
        Authority(WORK),
    );
    require(
        matches!(
            (take("platform"), take("profileVault")),
            ("windows", "credential-manager") | ("macos", "keychain")
        ),
        PlatformVault,
    );
    if !fields.is_empty() {
        return Err(vec![InvalidInput]);
    }
    if blockers.is_empty() {
        Ok(())
    } else {
        Err(blockers)
    }
}
