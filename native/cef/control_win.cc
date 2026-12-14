#include <windows.h>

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

// No network, external resources, user input, or page-provided URLs.
std::string Fixture() {
  constexpr char html[] =
      "<meta http-equiv=Content-Security-Policy "
      "content=\"default-src 'none'; script-src 'unsafe-inline'\">"
      "<input autocomplete=off><script>"
      "const field=document.querySelector('input');"
      "onkeydown=e=>{"
      "if(!e.isTrusted||e.code!=='Key'+e.key.toUpperCase())return;"
      "if(e.key==='r'){field.value='first';"
      "onbeforeunload=e=>{e.preventDefault();e.returnValue=true};"
      "document.title='ready'}"
      "if(e.key==='v'&&field.value==='first')document.title='retained';"
      "}</script>";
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
                      public CefJSDialogHandler,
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
  CefRefPtr<CefJSDialogHandler> GetJSDialogHandler() override { return this; }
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
  void OnContextCreated(CefRefPtr<CefBrowser>,
                        CefRefPtr<CefFrame> frame,
                        CefRefPtr<CefV8Context>) override {
    if (frame->IsMain() && frame->GetURL() == Fixture()) {
      frame->SendProcessMessage(
          PID_BROWSER, CefProcessMessage::Create(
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
    auto view =
        CefBrowserView::CreateBrowserView(this, Fixture(), CefBrowserSettings(),
                                          nullptr, nullptr, new ChromeView);
    window->AddChildView(view);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser>,
                      CefRefPtr<CefFrame> frame,
                      CefRefPtr<CefRequest> request,
                      bool,
                      bool) override {
    return !frame->IsMain() || request->GetURL() != Fixture();
  }
  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(
      CefRefPtr<CefBrowser>,
      CefRefPtr<CefFrame>,
      CefRefPtr<CefRequest> request,
      bool,
      bool,
      const CefString&,
      bool& disable_default) override {
    disable_default = request->GetURL() != Fixture();
    return nullptr;
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    const int id = browser->GetIdentifier();
    if (!tabs_.try_emplace(id).second) {
      Fail(30);
    } else if (stage_ == Start) {
      first_ = id;
      trace_ += "\ncreated A";
      stage_ = LoadingFirst;
      CefPostDelayedTask(TID_UI, base::BindOnce(&Control::Timeout, this),
                         12000);
    } else if (stage_ == Duplicating) {
      second_ = id;
      trace_ += "\ncreated B";
      stage_ = LoadingSecond;
    } else {
      Fail(31);
    }
  }

  bool OnProcessMessageReceived(CefRefPtr<CefBrowser> browser,
                                CefRefPtr<CefFrame> frame,
                                CefProcessId source,
                                CefRefPtr<CefProcessMessage> msg) override {
    if (source != PID_RENDERER || !frame->IsMain() ||
        frame->GetURL() != Fixture()) {
      return false;
    }
    const auto tab = tabs_.find(browser->GetIdentifier());
    if (tab == tabs_.end() || msg->GetName() != "restricted") {
      Fail(21);
    } else {
      tab->second.restricted = true;
      Ready(browser, tab->second);
    }
    return true;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> browser,
                 CefRefPtr<CefFrame> frame,
                 int) override {
    if (frame->IsMain() && frame->GetURL() == Fixture()) {
      const auto tab = tabs_.find(browser->GetIdentifier());
      if (tab == tabs_.end() || tab->second.loaded) {
        Fail(32);
      } else {
        tab->second.loaded = true;
        Ready(browser, tab->second);
      }
    }
  }
  void OnTitleChange(CefRefPtr<CefBrowser> browser,
                     const CefString& title) override {
    const int id = browser->GetIdentifier();
    if (stage_ == EditingFirst && id == first_ && title == "ready") {
      trace_ += "\nready A";
      Queue(Duplicate);
    } else if (stage_ == EditingSecond && id == second_ && title == "dirty") {
      trace_ += "\nready B";
      Queue(RequestVeto);
    } else if (stage_ == CheckingVeto && id == first_ && title == "retained") {
      trace_ += "\nretained A";
      Queue(RequestAccept);
    } else if (stage_ == CheckingCopy && id == second_ && title == "survived") {
      // Leave a sampling interval for the external helper census.
      trace_ += "\nretained B";
      Queue(CloseCopy, 2000);
    }
  }
  bool OnBeforeUnloadDialog(CefRefPtr<CefBrowser> browser,
                            const CefString&,
                            bool reload,
                            CefRefPtr<CefJSDialogCallback> callback) override {
    if (reload || browser->GetIdentifier() != first_ ||
        (stage_ != AwaitVeto && stage_ != AwaitAccept)) {
      Fail(33);
      callback->Continue(true, CefString());
    } else if (stage_ == AwaitVeto) {
      trace_ += "\nveto A";
      Queue(CheckVeto);
      callback->Continue(false, CefString());
    } else {
      trace_ += "\naccept A";
      stage_ = AwaitOriginalClose;
      callback->Continue(true, CefString());
    }
    return true;
  }
  void OnRenderProcessTerminated(CefRefPtr<CefBrowser>,
                                 TerminationStatus,
                                 int,
                                 const CefString&) override {
    Fail(22);
  }
  void OnBeforeClose(CefRefPtr<CefBrowser> browser) override {
    const int id = browser->GetIdentifier();
    if (!tabs_.erase(id)) {
      Fail(34);
    } else if (stage_ == AwaitOriginalClose && id == first_) {
      trace_ += "\nclosed A";
      Queue(CheckCopy);
    } else if (stage_ == AwaitCopyClose && id == second_ && tabs_.empty()) {
      trace_ += "\nclosed B";
      result_ = 0;
    } else {
      Fail(80 + stage_);
    }
    if (tabs_.empty()) {
      CefQuitMessageLoop();
    }
  }

  int result() const { return result_; }
  const std::string& receipt() const { return trace_; }

 private:
  // Run mutations on a later UI task. Command dispatch alone never advances
  // a check that depends on a tab, document, dialog or close observation.
  enum Stage {
    Start,
    LoadingFirst,
    EditingFirst,
    Duplicate,
    Duplicating,
    LoadingSecond,
    EditingSecond,
    RequestVeto,
    AwaitVeto,
    CheckVeto,
    CheckingVeto,
    RequestAccept,
    AwaitAccept,
    AwaitOriginalClose,
    CheckCopy,
    CheckingCopy,
    CloseCopy,
    AwaitCopyClose,
    Failed
  };
  struct Tab {
    bool loaded = false;
    bool restricted = false;
  };

  void Ready(CefRefPtr<CefBrowser> browser, const Tab& tab) {
    if (!tab.loaded || !tab.restricted || stage_ == Failed) {
      return;
    }
    const auto id = browser->GetIdentifier();
    const auto original = CefBrowserHost::GetBrowserByIdentifier(first_);
    const auto current = CefBrowserHost::GetBrowserByIdentifier(id);
    if (!original || !current || !current->IsSame(browser) ||
        browser->GetHost()->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME) {
      Fail(23);
      return;
    }
    if (stage_ == LoadingFirst && id == first_) {
      const auto view = CefBrowserView::GetForBrowser(browser);
      if (!view || !view->GetWindow() ||
          view->GetWindow()->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME ||
          view->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME) {
        Fail(23);
        return;
      }
      stage_ = EditingFirst;
      Key(browser, CEF_DOM_CODE_US_R, 'r');
    } else if (stage_ == LoadingSecond && id == second_) {
      const auto window = original->GetHost()->GetWindowHandle();
      if (original->IsSame(browser) || !original->GetMainFrame() ||
          original->GetMainFrame()->GetURL() != Fixture()) {
        Fail(36);
        return;
      }
      const auto other = browser->GetHost()->GetWindowHandle();
      const auto root = GetAncestor(window, GA_ROOT);
      const auto copy_root = GetAncestor(other, GA_ROOT);
      DWORD owner = 0;
      DWORD copy_owner = 0;
      if (!root || !copy_root || !GetWindowThreadProcessId(root, &owner) ||
          !GetWindowThreadProcessId(copy_root, &copy_owner) ||
          owner != GetCurrentProcessId() || copy_owner != owner) {
        Fail(40);
        return;
      }
      trace_ += root == copy_root ? "\nsame root" : "\ndistinct roots";
      if (root != copy_root && IsWindowVisible(copy_root)) {
        ShowWindow(copy_root, SW_HIDE);
      }
      if (!original->GetHost()->GetRequestContext()->IsSharingWith(
              browser->GetHost()->GetRequestContext())) {
        Fail(41);
        return;
      }
      Queue(EditingSecond);
    } else {
      Fail(37);
    }
  }

  void Queue(Stage next, int delay = 0) {
    stage_ = next;
    CefPostDelayedTask(TID_UI, base::BindOnce(&Control::Advance, this, next),
                       delay);
  }
  void Advance(Stage step) {
    if (stage_ != step) {
      return;
    }
    const bool original =
        step != EditingSecond && step != CheckCopy && step != CloseCopy;
    const auto browser =
        CefBrowserHost::GetBrowserByIdentifier(original ? first_ : second_);
    if (!browser || !browser->IsValid() || !browser->GetMainFrame() ||
        browser->GetMainFrame()->GetURL() != Fixture()) {
      Fail(38);
      return;
    }
    auto host = browser->GetHost();
    if (step == Duplicate) {
      const int command = cef_id_for_command_id_name("IDC_DUPLICATE_TAB");
      if (command < 0 || !host->CanExecuteChromeCommand(command)) {
        Fail(39);
        return;
      }
      stage_ = Duplicating;
      host->ExecuteChromeCommand(command, CEF_WOD_CURRENT_TAB);
    } else if (step == EditingSecond) {
      browser->GetMainFrame()->ExecuteJavaScript(
          "field.value='second';document.title='dirty'", Fixture(), 0);
    } else if (step == CheckVeto) {
      stage_ = CheckingVeto;
      Key(browser, CEF_DOM_CODE_US_V, 'v');
    } else if (step == CheckCopy) {
      // Re-query after OnBeforeClose returns. A late operation addressed to
      // the original must never resolve to the surviving equal-URL page.
      const auto retired = CefBrowserHost::GetBrowserByIdentifier(first_);
      if (retired && retired->IsValid()) {
        Fail(42);
        return;
      }
      trace_ += "\nretired A";
      stage_ = CheckingCopy;
      browser->GetMainFrame()->ExecuteJavaScript(
          "if(field.value==='second')document.title='survived'", Fixture(), 0);
    } else {
      stage_ = step == RequestVeto     ? AwaitVeto
               : step == RequestAccept ? AwaitAccept
                                       : AwaitCopyClose;
      host->CloseBrowser(false);
    }
  }
  void Key(CefRefPtr<CefBrowser> browser, cef_dom_code_t code, char letter) {
    CefKeyboardInputEvent key;
    key.dom_code = code;
    key.dom_key = CEF_DOM_KEY_UNICODE_FLAG | letter;
    key.windows_key_code = letter - 'a' + 'A';
    key.type = CEF_KEY_EVENT_RAWKEYDOWN;
    browser->GetHost()->SendKeyboardEvent(key);
    key.type = CEF_KEY_EVENT_KEYUP;
    browser->GetHost()->SendKeyboardEvent(key);
  }
  void Timeout() { Fail(50 + stage_); }
  void Fail(int result) {
    if (stage_ == Failed) {
      return;
    }
    result_ = result;
    stage_ = Failed;
    for (const auto& entry : tabs_) {
      const auto browser = CefBrowserHost::GetBrowserByIdentifier(entry.first);
      if (browser) {
        CefPostTask(TID_UI, base::BindOnce(&CefBrowserHost::CloseBrowser,
                                           browser->GetHost(), false));
      }
    }
  }
  std::string trace_ = CEF_VERSION;
  int first_ = -1;
  int second_ = -1;
  std::map<int, Tab> tabs_;
  Stage stage_ = Start;
  int result_ = 24;
  IMPLEMENT_REFCOUNTING(Control);
};

}  // namespace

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
