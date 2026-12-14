# Moving from Microsoft Edge to Rustriva

**The test case.** A user has separate personal and work profiles. The personal profile has an open workspace and a closed one. The open workspace contains a pinned tab, a collapsed group, and two copies of the same page used for different tasks. The user needs to select what to move, review exclusions, and reopen the same arrangement after restarting. Work data must stay in the work profile. Edge must remain usable throughout.

In a regular 0.4 window choose **Browser options → Preview import**. Select an Edge favorites HTML export, a Rustriva v1 session JSON file, or one of each. Use synthetic data. Each file is limited to 16 MiB. The preview reads the selected files once and shows counts and exclusions. Cancel to discard the review. The inspector remains read-only.

1. Select both [favorites.html](../fixtures/favorites.html) and [session-v1.json](../fixtures/session-v1.json). Expect three folders, four favorites, one skipped link, two window layouts and four tabs. The JSON file is a Rustriva interchange format.
2. Choose **Import to collection** within five minutes to store the reviewed copy locally. The browser verifies the saved items after reopening the collection. Source files, tabs and workspaces stay unchanged. Imported URLs never open during import.
3. Open **Browser options → Import history** after a restart or an interrupted operation. Check the newest entry before retrying. Selecting the same pair while the first copy is active requires a separate checkbox and **Import another copy**.
4. Choose **Browse** on an active batch. Review the title and site of one occurrence, then choose **Open page** to load it in a fresh temporary window. Closing the confirmation leaves the page unloaded. The access contract explains pagination and unavailable addresses.
5. Choose **Undo…** on the desired entry and confirm **Undo import**. A changed item prevents the entire undo. An undone entry keeps a receipt. See recovery and conflicts.

This preview stores titles and addresses without application-level encryption. Identifying closed Edge workspaces and reading synced tabs remain future work. Private windows and agent sessions have no access to the picker or import commands.

## Edge compatibility baseline

The reference Windows and macOS installations both reported Edge Stable 159.0.4402.55 on December 14, 2026. The [December 10 release notes](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-relnote-stable-channel) confirm that Edge 159 removed Workspaces V1. Microsoft reports that users who opened Edge 150 or later had already migrated. Unmigrated V1 workspaces are no longer accessible through the feature.

The [current Workspaces guide](https://support.microsoft.com/en-gb/edge/getting-started-with-microsoft-edge-workspaces) describes personal V2 workspaces for Microsoft and Microsoft Entra accounts. The [older administrator guide](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-workspaces) describes sharing, invitations, and OneDrive. Use the Stable release notes and the V1/V2 comparison for this baseline. A OneDrive folder cannot be assumed to contain V2 workspace state.

A **profile** owns cookies, credentials, favorites, policies, and services. A **workspace** organizes a set of tabs within one profile. A **group** organizes tabs within a window. An unlabelled window or a tab group alone cannot establish workspace identity.

| User action | Expected behavior | Prototype coverage |
| --- | --- | --- |
| Create a blank workspace or use existing tabs | Assign a name, color, and independent layout | In-memory catalog with optional initial contents |
| Switch and reopen | Restore order, selection, and groups. List workspaces by recent use | Tested with one active workspace per catalog and no live pages |
| Edit the name or color | Preserve identity, including when names collide | Both fields are editable. IDs last for the current process |
| Close, reopen, or delete | Closing preserves state. Deleting requires a separate action | Tested in memory. Restart recovery still requires storage |
| Switch in place or open a separate window | Exercise both modes where available in Edge's gradual rollout | Window management is pending |
| Resume on another device | Handle conflicting changes and deletions | No synchronization implemented |
| Invite others, share, or lock tabs | Retired V1 features fall outside the V2 baseline | Collaboration would require a separate service |

## Microsoft accounts

| Capability | Acceptance test | Dependency |
| --- | --- | --- |
| Website sign-in | Sign in and out of Outlook, OneDrive, and Microsoft 365. Preserve sessions across restarts as directed by the user | Engine support for cookies, popups, passkeys, MFA, and tenant policies |
| Rustriva account | Independently link and unlink a personal Microsoft account (MSA) and an organizational Microsoft Entra ID account | Dedicated desktop app registration, supported audience, and consent |
| Enterprise single sign-on | Test conditional access and supported platform-specific account flows with a test tenant | An organization may require a managed browser or compliant device |
| Edge Sync | Read and write authorized objects, observe propagation, and test revocation | No suitable public contract identified in the material reviewed |
| Rustriva sync | Opt in on two Rustriva installations and test recovery and conflict resolution | Separate infrastructure and privacy review. It would leave Edge unchanged |

Register a public desktop client for [personal and organizational accounts](https://learn.microsoft.com/en-us/entra/identity-platform/v2-supported-account-types). Use OpenID Connect and [Authorization Code with PKCE](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow) through the system browser or a supported broker. Check for redirect loops if Rustriva is the default browser. Request only the identity scopes required for sign-in. Never embed a client secret.

Use a maintained library to validate responses, issuer, audience, state, and nonce. Keep token caches separate by profile and protect them with operating system facilities. Unlinking a Rustriva profile and signing out of a website are distinct operations.

[Edge Sync](https://support.microsoft.com/en-us/edge/sign-in-to-sync-microsoft-edge-across-devices) describes replication between Edge installations. [Enterprise prerequisites](https://learn.microsoft.com/en-us/deployedge/microsoft-edge-enterprise-sync) also depend on tenant configuration. The [Graph bookmark resource](https://learn.microsoft.com/en-us/graph/api/resources/search-bookmark?view=graph-rest-1.0) represents an administrator-curated Microsoft Search answer. It cannot be treated as a user's browser favorites. A working Outlook or OneDrive session demonstrates web authentication alone.

## Migration coverage

Only the two readers specified below are implemented. The other paths describe experiments or explicit limits.

| Data | Proposed path | What to verify or disclose |
| --- | --- | --- |
| Favorites and folders | Confirmed HTML copy today, optional `bookmarks` API later | Empty folders, order, Unicode titles, addresses, and duplicates. Dates, icons, and toolbar placement need separate mapping |
| Open windows and tabs | Rustriva v1 reader today, future producer using `windows` and `tabs` | Preserve position, address, pin state, and selection. Report internal, private, or unreadable pages before transfer |
| Tab groups | Combine `tabGroups` and `tabs.groupId` in the selected profile | Preserve name, color, and collapsed state. Remap temporary IDs and distinguish saved groups that are closed |
| Open workspaces | Capture authorized windows and confirm each workspace name and color | No dedicated enumeration API found. Ask for explicit labels where metadata is unavailable |
| Closed workspaces and remote tabs | Open selected items in Edge on the source device, then capture them | Complete discovery and remote associations remain unverified. Compare against an independent inventory |
| Recently closed items | Evaluate `sessions` within its documented limits | Do not replay POST requests. History stacks, form data, script state, media playback, and scroll position may be unavailable |
| History and downloads | Request `history` and `downloads` separately with consent | Check date ranges, limits, and repeated visits. Leave downloaded files in place |
| Extensions | Inventory through `management` and reinstall explicitly from an authorized source | Verify ID, licensing, origin, updates, permissions, and each extension's own data |
| Passwords | Consider [desktop CSV export](https://support.microsoft.com/en-us/edge/export-passwords-in-microsoft-edge) only in a dedicated opt-in flow to protected storage | CSV exposes plaintext. The inspector does not accept password files. No credentials in Git, logs, or test data |
| Passkeys, cookies, and signed-in sessions | Use a compatible credential provider and sign in again as needed | Never copy cookies, tokens, encrypted stores, or keys from the Edge profile |
| Addresses, cards, and wallet | Evaluate authorized exports for each type or let the user re-enter data | Exclude payment information and provider verification from generic migration |
| Settings, search providers, startup pages, and permissions | Map supported settings explicitly and confirm exceptions | Distinguish user choices, site grants, and managed policy. Never lower protections silently |
| Legacy Collections | Follow [Microsoft's account-specific guidance](https://support.microsoft.com/en-us/edge/organize-your-ideas-with-collections-in-microsoft-edge) where available | Converting to favorites retains links. Notes and images need separate treatment |
| Installed web apps, PDF, reading mode, and split screen | Reinstall supported apps and test each feature and association | Two addresses alone cannot describe a saved layout or application |

## Input formats

### Favorites HTML

The reader accepts a UTF-8 subset of the Netscape bookmark format used by [Chromium](https://chromium.googlesource.com/chromium/src/+/main/chrome/browser/bookmarks/bookmark_html_writer.cc). See [Edge's HTML import guidance](https://support.microsoft.com/en-us/edge/import-your-favorites-and-passwords-in-microsoft-edge) and the [synthetic example](../fixtures/favorites.html). Each export needs the Netscape doctype and a root `DL` element. A folder uses `H3` followed by `DL`. Links use `A` with an `HREF` attribute.

The reader decodes entities, preserves order and empty folders, and allows up to 64 nested folders. Missing, invalid, credential-bearing, and non-HTTP(S) addresses count as skipped links. It never executes the document. It validates only the supported export structure.

[Ctrl+Shift+D in Edge](https://support.microsoft.com/en-us/edge/keyboard-shortcuts-in-microsoft-edge) saves open tabs to a new favorites folder. A user can name the folder after a workspace and export favorites to preserve at least the links. This changes favorites in Edge and should be a deliberate choice. It loses pin state, active selection, and grouping, and cannot discover closed workspaces.

### Session JSON v1

The [complete example](../fixtures/session-v1.json) represents one source profile. This is a Rustriva interchange format. A future exporter must create it explicitly.

- `version` must be `1`. The `windows` array must contain at least one window.
- Each window requires `incognito: false`, `groups`, and a nonempty `tabs` array. An optional `workspace` object supplies a nonblank `name` and `color`.
- Array position defines tab order. Exactly one tab per window must be active. Pinned tabs come first and cannot belong to groups in v1.
- Each group ID must be unique within its window and identify a single contiguous run of tabs. A missing or `null` group means the tab is ungrouped.
- Unknown fields, orphan references, unsupported addresses, and private windows invalidate the entire plan. Do not copy raw extension API objects into the format.

Both input formats have a 16 MiB limit. The inspector prints only counts or a bounded error message. The source file itself can contain sensitive titles and URL parameters.

## From preview to a real migration

1. **Capture with consent.** Start a Manifest V3 extension on demand, one category at a time. Exclude InPrivate windows before collecting content. Check the [Edge API matrix](https://learn.microsoft.com/en-us/microsoft-edge/extensions/developer-guide/api-support) and the [tabs](https://developer.chrome.com/docs/extensions/reference/api/tabs/) and [tabGroups](https://developer.chrome.com/docs/extensions/reference/api/tabGroups/) contracts. If tabs move during capture, discard the inconsistent snapshot and retry.
2. **Explain coverage.** For each category, report observed, eligible, ambiguous, and excluded items. Separate an unavailable category from a successfully read empty category. Omit URLs and titles from telemetry.
3. **Transfer locally.** Evaluate [Native Messaging](https://learn.microsoft.com/en-us/microsoft-edge/extensions/developer-guide/native-messaging) with a restricted extension origin, bounded messages, numbered chunks, and completeness checks. Keep sensitive intermediate files out of the repository.
4. **Apply after confirmation.** Write to a new destination or use a reversible transaction. Identify repeated imports by source, profile, batch, and position in the hierarchy. Preserve intentional duplicates and make repeated application of the same batch safe.
5. **Verify and undo.** Reopen the destination, compare the structure and counts, and record only the summary. An interruption must leave the previous destination and Edge profile intact. Load pages only on request.

[Architecture](architecture.md) · [Validation](validation.md) · [Overview](../README.md)
