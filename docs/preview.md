# Install and use the Rustriva preview

## Windows x64

1. Sign in to GitHub with access to the private Rustriva repository. Download the Windows x64 ZIP and `SHA256SUMS.txt` from the Releases page. Compare the ZIP hash with `Get-FileHash -Algorithm SHA256 <zip-path>` in PowerShell.
2. Extract the entire ZIP into a new folder. Double-click `rustriva.exe`. No compiler or terminal is required to launch it. Windows needs the [Microsoft Edge WebView2 Evergreen Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/). The runtime is installed separately.
3. Use a disposable browsing session to try tabs, workspaces, favorites and the import preview. The executable is unsigned and organizational application policies may block it. Keep those policies enabled.

## macOS arm64

Use the Mac instructions only when your release lists a verified macOS asset. The development app targets macOS 14 or later on Apple silicon and uses the bundled system WKWebView. Native preview archives use an ad hoc seal without Developer ID or notarization. Organizational or Gatekeeper policies may restrict launch.

## Update, back up and remove

Exit all Rustriva windows first. Back up the entire `Rustriva` application data directory under `%LOCALAPPDATA%` on Windows or `~/Library/Application Support/` on macOS. This copy can contain browsing data. Keep it private.

Extract the new version into a different folder and run it from there. Keep the prior version and backup. A same-profile update uses the existing Rustriva data directory. To roll back, close the new version, keep the current data as a separate copy and reopen the previous verified binary. If a later release documents a schema change, follow its backup and restore instructions before downgrading. Keep a single version running against a given profile.

To uninstall the portable preview, close it and delete only its extracted application folder. This preserves application data. To erase local browsing data as well, remove the Rustriva application data directory after retaining any backup you need. Rustriva does not install an application updater or set itself as the default browser.

## Preview limits

Rustriva uses platform web engines and the current build has partial Edge behavior. Microsoft browser-account linking, direct Edge Sync, live migration and extension installation from the Edge and Chrome stores remain unavailable. HTML favorites and explicit Rustriva exports can be previewed, imported into a separate collection and undone. Saved and imported URLs can contain private query parameters. Agent MCP sessions use their own disposable state. Avoid relying on the preview as the only copy of any data.

Rustriva is independent of Microsoft. `BUILD.json` identifies the package version, source revision and included binaries. The project license and third-party notices accompany each archive.
