# Install and use the Rustriva preview

## Windows x64

1. Download `Rustriva-Windows-x64-Setup.exe` or the portable Windows x64 ZIP and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Tony0380/rustriva/releases). Compare the downloaded file's hash with `Get-FileHash -Algorithm SHA256 "<download-path>"` in PowerShell. Older releases may only have a ZIP.
2. Run Setup to install for your user account, then open Rustriva from Start. For the portable edition, extract the entire ZIP into a new folder and double-click `rustriva.exe`. Windows needs the separately installed [WebView2 Evergreen Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/). Preview 0.8.1 and later do not require a separate Visual C++ Redistributable.
3. Setup and the browser are unsigned. Windows or organizational application policies may block them. Keep those protections enabled.

## macOS arm64

1. Download `Rustriva-macOS-arm64.dmg` or the portable macOS arm64 ZIP and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/Tony0380/rustriva/releases). Compare the downloaded file's hash with `shasum -a 256 "<download-path>"` in Terminal. Older releases may only have a ZIP.
2. Open the disk image, drag `Rustriva.app` to Applications, then eject the image. For the portable edition, double-click the ZIP in Finder and open the extracted app. The app needs Apple silicon and macOS 14 or later. It uses the system WKWebView.
3. The app uses an ad hoc signature. Gatekeeper or organizational policies may restrict launch because the app has no Developer ID signature or notarization. Keep those protections enabled.

## Update, back up and remove

Exit all Rustriva windows first. Back up the entire `Rustriva` application data directory under `%LOCALAPPDATA%` on Windows or `~/Library/Application Support/` on macOS. This copy can contain browsing data. Keep it private.

For versions with an integrated checker, open **Options → Help → About Rustriva** or enter `rustriva://settings/help`. Opening About checks for a newer official release. Installed copies can opt in to periodic checks. The installer only downloads after you choose to download it. Open the verified installer using the system confirmation or show it in its folder. Quit Rustriva before completing installation or replacing the Mac app. Reopen from Start or Applications with the same profile.

For a manual update from a release with no checker, download the verified installer or extract the new ZIP into a different folder. Keep the previous ZIP and a data backup. To roll back, close the new version, make a separate copy of the current data and reopen the previous verified portable binary or app. If a later release documents a schema change, follow its backup and restore instructions before downgrading. Keep a single version running against a given profile.

To uninstall on Windows, use **Settings → Apps → Installed apps → Rustriva → Uninstall**. On macOS, move the app from Applications to Trash. To remove a portable copy, delete only its extracted application folder. These actions leave profile data in place. To erase local browsing data as well, remove the data directory after retaining any backup you need.

## Preview limits

Rustriva uses platform web engines and the current build has partial Edge behavior. Microsoft browser-account linking, direct Edge Sync, live migration and extension installation from the Edge and Chrome stores remain unavailable. HTML favorites and explicit Rustriva exports can be previewed, imported into a separate collection and undone. Saved and imported URLs can contain private query parameters. Agent MCP sessions use their own disposable state. Avoid relying on the preview as the only copy of any data.

Rustriva is independent of Microsoft. `BUILD.json` identifies the package version, source revision and included binaries. The project license and third-party notices accompany each archive.
