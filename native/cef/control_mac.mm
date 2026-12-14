#import <Cocoa/Cocoa.h>

#include <cstdio>
#include <cstdlib>
#include <sys/stat.h>

#include <map>
#include <string>

#include "include/base/cef_callback.h"
#include "include/cef_app.h"
#include "include/cef_id_mappers.h"
#include "include/cef_parser.h"
#include "include/cef_sandbox_mac.h"
#include "include/cef_version_info.h"
#include "include/internal/cef_types_keyboard_codes.h"
#include "include/views/cef_browser_view.h"
#include "include/views/cef_window.h"
#include "include/wrapper/cef_closure_task.h"

#include "include/cef_application_mac.h"
#include "include/wrapper/cef_helpers.h"
#include "include/wrapper/cef_library_loader.h"

#ifndef CEF_USE_SANDBOX
#error The control requires the CEF sandbox.
#endif

namespace {

bool RandomChallenge(unsigned char (&bytes)[16]) {
  arc4random_buf(bytes, sizeof(bytes));
  return true;
}

// This bit records successful CEF sandbox initialization in this helper.
// It makes no claim about the effective policy of the operating system.
bool sandbox_ready = false;
bool RestrictedRenderer() { return sandbox_ready; }

bool PositionTestWindow(void* window) {
  NSWindow* host = [CAST_CEF_WINDOW_HANDLE_TO_NSVIEW(window) window];
  if (!host) {
    return false;
  }
  [host setFrameOrigin:NSMakePoint(-32000, -32000)];
  return true;
}

uintptr_t OwnedRoot(void* window) {
  NSWindow* host = [CAST_CEF_WINDOW_HANDLE_TO_NSVIEW(window) window];
#if __has_feature(objc_arc)
  return reinterpret_cast<uintptr_t>((__bridge void*)host);
#else
  return reinterpret_cast<uintptr_t>(host);
#endif
}

const char* CompareWindows(void* window, void* other, bool hide = true) {
  NSWindow* first = [CAST_CEF_WINDOW_HANDLE_TO_NSVIEW(window) window];
  NSWindow* second = [CAST_CEF_WINDOW_HANDLE_TO_NSVIEW(other) window];
  if (!first || !second) {
    return nullptr;
  }
  if (hide && first != second) {
    [second orderOut:nil];
  }
  return first == second ? "\nsame root" : "\ndistinct roots";
}

}  // namespace

#include "control.h"

#if defined(RUSTRIVA_HELPER)
int main(int argc, char** argv) {
  CefScopedSandboxContext sandbox;
  if (!sandbox.Initialize(argc, argv)) {
    return 14;
  }
  sandbox_ready = true;
  CefScopedLibraryLoader loader;
  if (!loader.LoadInHelper()) {
    return 15;
  }
  return CefExecuteProcess(CefMainArgs(argc, argv), new Control, nullptr);
}
#else
@interface ControlApplication : NSApplication <CefAppProtocol>
@property(nonatomic, assign) BOOL handlingSendEvent;
@end

@implementation ControlApplication
@synthesize handlingSendEvent = handlingSendEvent_;

- (BOOL)isHandlingSendEvent {
  return self.handlingSendEvent;
}
- (void)sendEvent:(NSEvent*)event {
  CefScopedSendingEvent scope;
  [super sendEvent:event];
}
@end

int main(int argc, char** argv) {
  CefScopedLibraryLoader loader;
  if (!loader.LoadInMain() || strcmp(cef_version_full(), CEF_VERSION) != 0) {
    return 10;
  }
  @autoreleasepool {
    [ControlApplication sharedApplication];
    const char* root = std::getenv("RUSTRIVA_CONTROL_ROOT");
    if (!root || root[0] != '/' || ![NSApp isKindOfClass:[ControlApplication class]]) {
      return 11;
    }
    const auto state = std::string(root) + "/state";
    if (mkdir(state.c_str(), 0700) != 0 && !CanResumeTrial(root)) {
      return 11;
    }
    CefSettings settings;
    CefString(&settings.root_cache_path) = state;
    CefString(&settings.cache_path) = state;
    settings.command_line_args_disabled = true;
    settings.log_severity = LOGSEVERITY_DISABLE;
    CefRefPtr<Control> app = new Control;
    if (!app->ConfigureCompanion(root) ||
        !CefInitialize(CefMainArgs(argc, argv), settings, app, nullptr)) {
      return 12;
    }
    CefRunMessageLoop();
    const int result = app->result();
    const auto receipt = app->receipt();
    app = nullptr;
    CefShutdown();
    if (result != 0) {
      return result;
    }
    auto* out = std::fopen((std::string(root) + "/passed").c_str(), "wx");
    if (!out) {
      return 13;
    }
    const auto count = std::fwrite(receipt.data(), 1, receipt.size(), out);
    return std::fclose(out) == 0 && count == receipt.size() ? 0 : 13;
  }
}
#endif
