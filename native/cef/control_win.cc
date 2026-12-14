#include <windows.h>

#include <string>

#include "include/base/cef_callback.h"
#include "include/cef_app.h"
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

// No network, external resources, user input, or page-provided URLs.
std::string Fixture() {
  constexpr char html[] =
      "<meta http-equiv=Content-Security-Policy "
      "content=\"default-src 'none'; script-src 'unsafe-inline'\">"
      "<script>onkeydown=e=>{if(e.isTrusted && e.code==='KeyR' && e.key==='r')"
      "document.title='received'}</script>";
  return "data:text/html;base64," +
         CefBase64Encode(html, sizeof(html) - 1).ToString();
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
      GetTokenInformation(token, TokenIntegrityLevel, buffer, sizeof(buffer),
                          &length);
  CloseHandle(token);
  if (!restricted) {
    return false;
  }
  auto sid = reinterpret_cast<TOKEN_MANDATORY_LABEL*>(buffer)->Label.Sid;
  return *GetSidSubAuthority(sid, *GetSidSubAuthorityCount(sid) - 1) <=
         SECURITY_MANDATORY_LOW_RID;
}

class ChromeView final : public CefBrowserViewDelegate {
 public:
  cef_runtime_style_t GetBrowserRuntimeStyle() override {
    return CEF_RUNTIME_STYLE_CHROME;
  }
  IMPLEMENT_REFCOUNTING(ChromeView);
};

class Control final : public CefApp,
                      public CefBrowserProcessHandler,
                      public CefRenderProcessHandler,
                      public CefWindowDelegate,
                      public CefClient,
                      public CefDisplayHandler,
                      public CefLifeSpanHandler,
                      public CefLoadHandler,
                      public CefRequestHandler {
 public:
  CefRefPtr<CefBrowserProcessHandler> GetBrowserProcessHandler() override {
    return this;
  }
  CefRefPtr<CefRenderProcessHandler> GetRenderProcessHandler() override {
    return this;
  }
  CefRefPtr<CefClient> GetDefaultClient() override { return this; }
  CefRefPtr<CefDisplayHandler> GetDisplayHandler() override { return this; }
  CefRefPtr<CefLifeSpanHandler> GetLifeSpanHandler() override { return this; }
  CefRefPtr<CefLoadHandler> GetLoadHandler() override { return this; }
  CefRefPtr<CefRequestHandler> GetRequestHandler() override { return this; }

  void OnBeforeCommandLineProcessing(const CefString& type,
                                     CefRefPtr<CefCommandLine> cmd) override {
    if (type.empty()) {
      cmd->AppendSwitch("disable-background-networking");
      cmd->AppendSwitch("disable-component-update");
      cmd->AppendSwitch("disable-extensions");
      cmd->AppendSwitchWithValue("host-resolver-rules", "MAP * ~NOTFOUND");
    }
  }

  // Renderer-side self-check. This one-bit diagnostic has no product authority.
  void OnContextCreated(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame> frame,
                        CefRefPtr<CefV8Context>) override {
    if (frame->IsMain() && frame->GetURL() == Fixture()) {
      frame->SendProcessMessage(PID_BROWSER, CefProcessMessage::Create(
          RestrictedRenderer() ? "restricted" : "unverified"));
    }
  }

  void OnContextInitialized() override {
    CefWindow::CreateTopLevelWindow(this);
  }
  cef_runtime_style_t GetWindowRuntimeStyle() override {
    return CEF_RUNTIME_STYLE_CHROME;
  }
  void OnWindowCreated(CefRefPtr<CefWindow> window) override {
    // Keep Views hidden. Inject only into this control's web contents.
    auto view = CefBrowserView::CreateBrowserView(
        this, Fixture(), CefBrowserSettings(), nullptr, nullptr, new ChromeView);
    window->AddChildView(view);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser>, CefRefPtr<CefFrame> frame,
                      CefRefPtr<CefRequest> request, bool, bool) override {
    return !frame->IsMain() || request->GetURL() != Fixture();
  }
  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(
      CefRefPtr<CefBrowser>, CefRefPtr<CefFrame>, CefRefPtr<CefRequest> request,
      bool, bool, const CefString&, bool& disable_default) override {
    disable_default = request->GetURL() != Fixture();
    return nullptr;
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    CefPostDelayedTask(TID_UI, base::BindOnce(&Control::Finish, this, browser,
                                              20), 10000);
  }
  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> browser,
                                CefRefPtr<CefFrame> frame, CefProcessId source,
                                CefRefPtr<CefProcessMessage> msg) override {
    if (source != PID_RENDERER || !frame->IsMain() ||
        frame->GetURL() != Fixture()) {
      return false;
    }
    if (msg->GetName() != "restricted") {
      Finish(browser, 21);
    } else {
      restricted_ = true;
      MaybeSendKey(browser);
    }
    return true;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> browser, CefRefPtr<CefFrame> frame,
                 int) override {
    if (frame->IsMain() && frame->GetURL() == Fixture()) {
      loaded_ = true;
      MaybeSendKey(browser);
    }
  }
  void OnTitleChange(CefRefPtr<CefBrowser> browser,
                     const CefString& title) override {
    if (sent_ && title == "received") {
      Finish(browser, 0);
    }
  }
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser> browser,
                                 TerminationStatus, int,
                                 const CefString&) override {
    if (finished_) {
      result_ = 22;
    } else {
      Finish(browser, 22);
    }
  }
  void OnBeforeClose(CefRefPtr<CefBrowser>) override { CefQuitMessageLoop(); }

  int result() const { return result_; }

 private:
  void MaybeSendKey(CefRefPtr<CefBrowser> browser) {
    if (!loaded_ || !restricted_ || sent_ || finished_) {
      return;
    }
    const auto view = CefBrowserView::GetForBrowser(browser);
    if (!view || !view->GetWindow() ||
        view->GetWindow()->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME ||
        view->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME ||
        browser->GetHost()->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME) {
      Finish(browser, 23);
      return;
    }
    sent_ = true;
    CefKeyboardInputEvent key;
    key.dom_code = CEF_DOM_CODE_US_R;
    key.dom_key = CEF_DOM_KEY_UNICODE_FLAG | 'r';
    key.windows_key_code = 'R';
    key.type = CEF_KEY_EVENT_RAWKEYDOWN;
    browser->GetHost()->SendKeyboardEvent(key);
    key.type = CEF_KEY_EVENT_KEYUP;
    browser->GetHost()->SendKeyboardEvent(key);
  }
  void Finish(CefRefPtr<CefBrowser> browser, int result) {
    if (finished_) {
      return;
    }
    finished_ = true;
    result_ = result;
    // Leave a sampling interval for the external helper census.
    CefPostDelayedTask(TID_UI, base::BindOnce(&CefBrowserHost::CloseBrowser,
                                             browser->GetHost(), false),
                       result == 0 ? 2000 : 0);
  }
  bool loaded_ = false;
  bool restricted_ = false;
  bool sent_ = false;
  bool finished_ = false;
  int result_ = 24;
  IMPLEMENT_REFCOUNTING(Control);
};

}  // namespace

CEF_BOOTSTRAP_EXPORT int RunWinMain(HINSTANCE instance, LPWSTR, int,
                                    void* sandbox, cef_version_info_t* info) {
  if (!sandbox || !info || info->size < CEF_VERSION_INFO_SIZE_WITH_SANDBOX_HASH ||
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
  if (!CreateDirectoryW(state.c_str(), nullptr)) {
    return 11;
  }
  CefSettings settings;
  CefString(&settings.root_cache_path) = state;
  CefString(&settings.cache_path) = state;
  settings.command_line_args_disabled = true;
  settings.log_severity = LOGSEVERITY_DISABLE;
  if (!CefInitialize(args, settings, app, sandbox)) {
    return 12;
  }
  CefRunMessageLoop();
  const int result = app->result();
  app = nullptr;
  CefShutdown();
  if (result != 0) {
    return result;
  }
  HANDLE file = CreateFileW((root + L"\\passed").c_str(), GENERIC_WRITE, 0,
                            nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
  if (file == INVALID_HANDLE_VALUE) {
    return 13;
  }
  constexpr char receipt[] = CEF_VERSION;
  DWORD written = 0;
  bool ok = WriteFile(file, receipt, sizeof(receipt) - 1, &written, nullptr);
  CloseHandle(file);
  return ok && written == sizeof(receipt) - 1 ? 0 : 13;
}
