# Supplemental dependency notices

The preview gatherer uses the locked Cargo graph for each target and incorporates license material from the corresponding registry packages. It adds these original text files for Windows:

- `webview2-rs-MIT.txt` is the [upstream MIT license at edc2caf](https://github.com/wravery/webview2-rs/blob/edc2caf886175ccaebe86078c9cfe1ae2a187328/LICENSE), also present byte-for-byte at the revision used by the callback macro package, `dffa41a8a46d3f5565eefbff2de57d38d399f158`. The two bindings packages and the callback macro package omit the workspace license from their crates.io archives.
- The [Microsoft.Web.WebView2 1.0.3800.47 NuGet package](https://www.nuget.org/packages/Microsoft.Web.WebView2/1.0.3800.47) supplies the SDK license and notice. Its x64 static-loader member matches the one linked by `webview2-com-sys 0.39.1` with SHA-256 `89c6b872783b8f6c3cedbff618adb42082d455c615453ae10cfc753f1e8f25d8`. Rustriva uses the separately installed Evergreen runtime.

The SQLite engine is included through the locked `libsqlite3-sys` bundled build. The [SQLite public domain statement](https://www.sqlite.org/copyright.html) covers the SQLite engine and the registry license covers the Rust wrapper. No vendor browser installer or research artifact belongs in a preview archive.

The Apple silicon build includes bindings from the objc2 workspace. Its supplement contains the [upstream licensing statement](https://github.com/madsmtm/objc2/blob/7b1abfd750a2cacaea71d6a56ecfb83cb7de560b/LICENSE.md) and the [SPDX MIT text](https://github.com/spdx/license-list-data/blob/v3.27.0/text/MIT.txt) for registry packages that omit the workspace notice. The upstream statement is byte-identical across the locked source revisions of the affected packages. It describes the upstream distinction between bindings and the Apple SDK used to link them. The system WKWebView and Xcode SDK are not redistributed.
