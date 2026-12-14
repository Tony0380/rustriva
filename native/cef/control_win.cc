#include <windows.h>
#include <bcrypt.h>

#include <map>
#include <string>

#include "include/base/cef_callback.h"
#include "include/cef_app.h"
#include "include/cef_id_mappers.h"
#include "include/cef_parser.h"
#include "include/cef_sandbox_win.h"
#include "include/cef_version_info.h"
#include "include/internal/cef_types_keyboard_codes.h"
#include "include/views/cef_browser_view.h"
#include "include/views/cef_window.h"
#include "include/wrapper/cef_closure_task.h"

#ifndef CEF_USE_BOOTSTRAP
#error The control must run via the sandbox bootstrap.
#endif

namespace {

bool RandomChallenge(unsigned char (&bytes)[16]) {
  return BCryptGenRandom(nullptr, bytes, sizeof(bytes),
                         BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0;
}

bool RestrictedRenderer() {
  BOOL in_job = FALSE;
  HANDLE token;
  if (!IsProcessInJob(GetCurrentProcess(), nullptr, &in_job) || !in_job ||
      !OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &token)) {
    return false;
  }
  alignas(TOKEN_MANDATORY_LABEL)
      BYTE buffer[sizeof(TOKEN_MANDATORY_LABEL) + SECURITY_MAX_SID_SIZE];
  DWORD length;
  bool restricted = IsTokenRestricted(token) &&
                    GetTokenInformation(token, TokenIntegrityLevel, buffer,
                                        sizeof(buffer), &length);
  CloseHandle(token);
  if (!restricted) {
    return false;
  }
  auto sid = reinterpret_cast<TOKEN_MANDATORY_LABEL*>(buffer)->Label.Sid;
  return *GetSidSubAuthority(sid, *GetSidSubAuthorityCount(sid) - 1) <=
         SECURITY_MANDATORY_LOW_RID;
}

bool PositionTestWindow(HWND window) {
  const auto root = GetAncestor(window, GA_ROOT);
  DWORD owner = 0;
  return root && GetWindowThreadProcessId(root, &owner) &&
         owner == GetCurrentProcessId() &&
         SetWindowPos(root, nullptr, -32000, -32000, 640, 480,
                      SWP_NOACTIVATE | SWP_NOZORDER);
}

uintptr_t OwnedRoot(HWND window) {
  const auto root = GetAncestor(window, GA_ROOT);
  DWORD owner = 0;
  return root && GetWindowThreadProcessId(root, &owner) &&
                 owner == GetCurrentProcessId()
             ? reinterpret_cast<uintptr_t>(root)
             : 0;
}

const char* CompareWindows(HWND window, HWND other, bool hide = true) {
  const auto root = OwnedRoot(window);
  const auto copy_root = OwnedRoot(other);
  if (!root || !copy_root) {
    return nullptr;
  }
  if (hide && root != copy_root && IsWindowVisible(reinterpret_cast<HWND>(copy_root))) {
    ShowWindow(reinterpret_cast<HWND>(copy_root), SW_HIDE);
  }
  return root == copy_root ? "\nsame root" : "\ndistinct roots";
}

}  // namespace

#include "control.h"

CEF_BOOTSTRAP_EXPORT int RunWinMain(HINSTANCE instance,
                                    LPWSTR,
                                    int,
                                    void* sandbox,
                                    cef_version_info_t* info) {
  if (!sandbox || !info ||
      info->size < CEF_VERSION_INFO_SIZE_WITH_SANDBOX_HASH ||
      strcmp(info->sandbox_compat_hash, CEF_SANDBOX_COMPAT_HASH) != 0 ||
      strcmp(cef_version_full(), CEF_VERSION) != 0) {
    return 10;
  }
  CefMainArgs args(instance);
  CefRefPtr<Control> app = new Control;
  const int child_result = CefExecuteProcess(args, app, sandbox);
  if (child_result >= 0) {
    return child_result;
  }
  wchar_t directory[MAX_PATH];
  const DWORD length =
      GetEnvironmentVariableW(L"RUSTRIVA_CONTROL_ROOT", directory, MAX_PATH);
  if (!length || length >= MAX_PATH) {
    return 11;
  }
  const std::wstring root(directory);
  const auto state = root + L"\\state";
  if (!CreateDirectoryW(state.c_str(), nullptr) && !CanResumeTrial(root)) {
    return 11;
  }
  CefSettings settings;
  CefString(&settings.root_cache_path) = state;
  CefString(&settings.cache_path) = state;
  settings.command_line_args_disabled = true;
  settings.log_severity = LOGSEVERITY_DISABLE;
  if (!app->ConfigureCompanion(root) || !CefInitialize(args, settings, app, sandbox)) {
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
  HANDLE file =
      CreateFileW((root + L"\\passed").c_str(), GENERIC_WRITE, 0, nullptr,
                  CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return 13;
  }
  DWORD written = 0;
  bool ok = WriteFile(file, receipt.data(), static_cast<DWORD>(receipt.size()),
                      &written, nullptr);
  CloseHandle(file);
  return ok && written == receipt.size() ? 0 : 13;
}
