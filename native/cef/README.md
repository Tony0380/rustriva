# ENG-01 and ENG-02 · Packaged CEF control

This isolated experiment tests the host study
from repository baseline `b19af4f`. It has no Cargo dependency, product window,
agent endpoint or access to a daily browser profile. It runs only the embedded
synthetic fixture. Leave the stock `cefsimple` binary closed. It has a remote
default page and is built only to compare SDK packaging.

## Reproduce

Use Python 3.11.9 or later from the repository root. The first command is
offline. The others check the live [CEF build index](https://cef-builds.spotifycdn.com/index.json).

```sh
python -B -m unittest discover -s native/cef -v
python -B native/cef/probe.py index
python -B native/cef/probe.py mac-sdk
```

`mac-sdk` verifies the 317 MB standard archive and reads the arm64 headers
of its Release framework and sandbox dylib on any build machine. It does
not load the framework, inspect a local browser or certify a signed bundle.

On Apple silicon with full Xcode and CMake, run
`python3 -I -B -S native/cef/probe.py macos`. This builds the same control
inside the verified SDK's sample bundle layout, replaces both entry points
in the temporary tree, and checks ad hoc arm64 seals before launching.
Each helper must initialize the CEF sandbox before loading the library.
The renderer reports successful initialization. Effective OS restrictions
still need independent verification. Neither the system browser nor any
distribution signing identity participates. Use `--require-same-window`
to turn a distinct Cocoa window into a failing topology check.

On Windows x64, use a Visual Studio 2022 C++ toolchain, CMake 3.21+ and the
Windows SDK. Supply installed paths if the tools are absent from PATH.
The following PowerShell invocation uses the tested Build Tools layout.

```powershell
$tools = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools"
$cmake = Join-Path $tools 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
$sign = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe"
python -B native/cef/probe.py windows --cmake $cmake --signtool $sign
```

`windows` fetches 517 MB, builds the stock sample and the instrumented client
DLL in Release mode, and runs three isolated trials. Each has a fresh data root.
The initial Views window stays hidden. A native duplicate may briefly appear
before the probe identifies and hides its own second window. Append
`--require-same-window` to fail when the two pages use separate Win32 roots.
The SDK grants its required LPAC read/execute access to the disposable output
folders only. The runner removes its work directory at exit. Either archive
check accepts `--archives DIR` to reuse files under their original names.
There is no installer, certificate import, shared runtime or update step.

## Trust boundary

The [pins](probe.py) select Stable `158.0.7+g8900448+chromium-158.0.8127.108`
and sandbox ABI `289b33a8be8a12a3` on both platforms. This is the study pin.
It carries no claim of current patch coverage. The index supplies names,
sizes and SHA-1. Additional SHA-256 pins were measured locally on 2026-12-14
from those HTTPS downloads. They detect changes on repeat downloads.

The Windows signed package supplies a separate catalog. The runner checks
the actual SDK runtime files and locales with SignTool against that catalog.
It also verifies the SHA-256 of both bootstrap copies against the standard SDK.
The SDK bootstrap is **unsigned** and outside the catalog. The client DLL is
locally compiled. This evidence is limited to local development.
[CEF sandbox requirements](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/docs/sandbox_setup.md)
and [distribution signing](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/docs/code_signing.md)
remain separate gates. Retain the CEF and Chromium licenses and third-party
notices in any future distribution. No SDK files are vendored here.

## ENG-02 · Duplicate pages and close veto on 2026-12-14

The Windows control at `14e17ec` passed again before the new experiment.
The extended [client](control_win.cc) then passed **three of three** Windows
x64 trials on the same CEF pin. Each OS sample found one GPU, two utility
and three renderer processes. The following observations came from each
trial, with a new cache directory and no extension or debugging connection.

1. A trusted synthetic R key populated page A and installed a beforeunload
   handler. The probe resolved [IDC_DUPLICATE_TAB](https://github.com/chromium/chromium/blob/5ff9b21a37fbc784561076fb23670ae4694bb605/chrome/app/chrome_command_ids.h#L50)
   by name, checked availability and used the [Chrome command API](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/include/cef_browser.h#L1067-L1088).
2. The second creation callback identified B. Both loaded the exact same
   embedded URL. Both reported Chrome style and restricted main-frame
   renderers. Their [running CEF identities](https://github.com/chromiumembedded/cef/blob/89004482e7003e635a6178275ac8c294c1512103/include/cef_browser.h#L124-L138)
   differed and their request contexts shared storage. A fixed fixture
   script set B's input to a different value.
3. The first ordinary close of A invoked the CEF beforeunload callback.
   The probe canceled it. A trusted V key confirmed A's original value
   survived. The second request received explicit acceptance. After
   `OnBeforeClose` returned, lookup by A's ID yielded no valid browser.
   B still held its independent input value and then closed normally.
4. The post-shutdown receipt contains the version and ordered synthetic
   labels only. The reader rejected every single-line omission from all
   three receipts. Six offline tests include wrong-target, out-of-order,
   missing and extra events. This tests detection during receipt replay.
   Live model resynchronization after event loss remains untested.

**Same-window gate failed.** All three duplicates had different
process-owned Win32 root windows from their originals. A separate strict
trial stopped with `native duplicate used distinct top-level windows`.
This result applies to this Views host and command. Same-strip membership,
ordering and cross-window transfer remain unproven. In an exploratory run
the copied page did not acknowledge direct D-key injection even with a focus
request. The fixed script above proves document state only. It provides no
keyboard-routing evidence on B.

| Capability | Windows x64 | macOS arm64 |
| --- | --- | --- |
| Sandboxed Chrome-style CEF control | Verified in the local development package | SDK hashes and headers only |
| Same-URL identities, canceled and accepted close, survivor state | Passed | Native run pending |
| One top-level window for this duplicate command | Failed | Native run pending |
| Companion enumeration, ordering, transfer and worker restart | Extension disabled in this direct control | Native run pending |

Next, repeat with a normal Chrome tab strip and a dedicated local test
origin for the first-party companion. Compare native membership, ordering
and selection after an event gap and service-worker restart. Keep the
direct probe independent. The hosted WKWebView checks exercise a separate
engine. They do not qualify CEF on macOS.

## ENG-01 · Original package evidence on 2026-12-14

- **Windows 11 Pro x64, build 26300.** MSVC 19.44, SDK 10.0.26100.0,
  CMake 3.31.6. Windows reported valid Spotify AB signatures on the signed
  archive's catalog, `chrome_elf.dll` and `libcef.dll`. The unmodified SDK
  payload passed catalog checks including 220 locale files. The stock
  `cefsimple` target built. Only the instrumented control was executed.
- **Three of three Windows trials passed.** Every sample observed one GPU,
  two utility and three renderer processes. After making the disposable
  cache path explicit and failing on late renderer crashes, a rebuilt client
  repeated the same three results. A pre-existing state directory stopped
  the control with code 11 and no receipt. Disabling the sandbox stopped
  CMake at configure time. Four offline test cases passed.
- **Runtime checks.** The bootstrap must pass sandbox state and the expected
  ABI, and loaded CEF must match the full tuple. The top-level Views window,
  BrowserView and BrowserHost must each report Chrome style. The main frame's
  renderer checks its restricted Windows token, integrity level at or below
  low, and job membership. Its private diagnostic message carries a single
  result. After load, CEF sends a key down/up directly to the fixture. The
  fixture acknowledges a trusted `KeyR` keydown with the expected character.
  Success requires a version receipt written after shutdown, exit zero and
  a separate OS sample observing renderer, GPU and utility children.
- **macOS arm64.** Package hashes and both Release Mach-O headers passed.
  No native Mac runner was available for this control. A native launch,
  signatures, helper sandbox, AppKit input and actual Chrome style are open.
  On an arm64 Mac with Xcode, verify the pinned archive, build the stock
  helper layout with sandbox enabled, port the hidden observation callbacks
  to the AppKit entry point and verify nested signatures before launch.
  Keep the Mac Edge hold separate.

Sampling can miss a short-lived child. A missing required role fails the run.
This does not establish a complete process census, utility sandbox policy,
network isolation, keyboard routing through the OS, profile separation,
tab control, session recovery or a shipping package. ENG-01 remains open
on macOS and the host choice remains open on both platforms.
