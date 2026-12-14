# ENG-01 · Packaged CEF control

This isolated experiment tests the host study
at repository baseline `b19af4f`. It has no Cargo dependency, product window,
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
DLL in Release mode, and runs three hidden trials. Each has a fresh data root.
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

## Evidence on 2026-12-14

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
