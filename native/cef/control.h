// Shared lifecycle for the two native controls. Include after the OS adapters.
#pragma once

#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <set>

namespace {

#if !defined(RUSTRIVA_HELPER)
// Only the profile rehearsal may reuse a state directory. Its random marker
// lives inside the trial's own first-launch state and never goes to a page.
bool CanResumeTrial(const std::filesystem::path& root) {
  const auto* key = std::getenv("RUSTRIVA_CONTROL_REOPEN");
  if (!key || std::string(key).size() != 32 ||
      std::string(key).find_first_not_of("0123456789abcdef") !=
          std::string::npos) {
    return false;
  }
  const auto state = root / "state";
  return std::filesystem::is_regular_file(root / "companion" / "config.js") &&
         !std::filesystem::is_symlink(state) &&
         std::filesystem::is_regular_file(state / key);
}
#endif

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

  bool ConfigureCompanion(const std::filesystem::path& root) {
    if (!std::filesystem::is_regular_file(root / "companion" / "config.js")) {
      return true;
    }
    const auto* port = std::getenv("RUSTRIVA_CONTROL_PORT");
    const auto* token = std::getenv("RUSTRIVA_CONTROL_RUN");
    const auto* profile = std::getenv("RUSTRIVA_CONTROL_SCOPE");
    if (!port || !token || !*port || std::string(port).size() > 5 ||
        std::string(port).find_first_not_of("0123456789") != std::string::npos ||
        !profile || std::string(profile).size() != 32 ||
        std::string(profile).find_first_not_of("0123456789abcdef") !=
            std::string::npos ||
        std::string(token).size() != 32 ||
        std::string(token).find_first_not_of("0123456789abcdef") !=
            std::string::npos) {
      return false;
    }
    directory_ = root;
    profile_ = profile;
    run_ = token;
    const auto origin = std::string("http://127.0.0.1:") + port;
    entry_ = origin + "/start/" + token;
    page_ = origin + "/page";
    endpoint_ = origin + "/result/" + token;
    return true;
  }

  void OnBeforeCommandLineProcessing(const CefString& type,
                                     CefRefPtr<CefCommandLine> cmd) override {
    if (type.empty()) {
      cmd->AppendSwitch("disable-background-networking");
      cmd->AppendSwitch("disable-component-update");
      if (entry_.empty()) {
        cmd->AppendSwitch("disable-extensions");
      } else {
        const CefString extension((directory_ / "companion").native());
        cmd->AppendSwitchWithValue("disable-extensions-except", extension);
        cmd->AppendSwitchWithValue("load-extension", extension);
        cmd->AppendSwitch("disable-sync");
        cmd->AppendSwitch("disable-backgrounding-occluded-windows");
      }
      cmd->AppendSwitchWithValue("host-resolver-rules",
                                  "MAP * ~NOTFOUND, EXCLUDE 127.0.0.1");
    }
  }

  // Renderer-side self-check. This one-bit diagnostic has no product authority.
  void OnContextCreated(CefRefPtr<CefBrowser>,
                        CefRefPtr<CefFrame> frame,
                        CefRefPtr<CefV8Context>) override {
    if (frame->IsMain() && (frame->GetURL() == Fixture() ||
          frame->GetURL().ToString().find("http://127.0.0.1:") == 0)) {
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
        CefBrowserView::CreateBrowserView(this, entry_.empty() ? Fixture() : entry_, CefBrowserSettings(),
                                          nullptr, nullptr, new ChromeView);
    window->AddChildView(view);
  }
  bool OnBeforeBrowse(CefRefPtr<CefBrowser>,
                      CefRefPtr<CefFrame> frame,
                      CefRefPtr<CefRequest> request,
                      bool,
                      bool) override {
    return !frame->IsMain() || !AllowedPage(request->GetURL());
  }
  CefRefPtr<CefResourceRequestHandler> GetResourceRequestHandler(
      CefRefPtr<CefBrowser>,
      CefRefPtr<CefFrame>,
      CefRefPtr<CefRequest> request,
      bool,
      bool,
      const CefString&,
      bool& disable_default) override {
    const auto url = request->GetURL();
    disable_default = !AllowedPage(url) && (entry_.empty() ||
        (url != endpoint_ && url.ToString().find(
           "chrome-extension://mmhaaaogaiffhodpfoifkgcohohjdhff/") != 0));
    return nullptr;
  }
  void OnAfterCreated(CefRefPtr<CefBrowser> browser) override {
    const int id = browser->GetIdentifier();
    if (!tabs_.try_emplace(id).second) {
      Fail(30);
    } else if (!entry_.empty()) {
      if (!created_.insert(id).second) {
        Fail(43);
        return;
      }
      tabs_.at(id).browser = browser;
      trace_ += "\ncreated " + std::to_string(id);
      if (created_.size() == 1) {
        CefPostDelayedTask(TID_UI, base::BindOnce(&Control::FinishProbe, this), 50);
      }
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
        !AllowedPage(frame->GetURL())) {
      return false;
    }
    const auto tab = tabs_.find(browser->GetIdentifier());
    if (tab == tabs_.end() || msg->GetName() != "restricted") {
      Fail(21);
    } else {
      const bool first_context = !tab->second.restricted;
      tab->second.restricted = true;
      if (entry_.empty()) {
        Ready(browser, tab->second);
      } else if (first_context) {
        trace_ += "\nrestricted";
      }
    }
    return true;
  }
  void OnLoadEnd(CefRefPtr<CefBrowser> browser,
                 CefRefPtr<CefFrame> frame,
                 int) override {
    if (!entry_.empty()) {
      if (frame->IsMain() && AllowedPage(frame->GetURL())) {
        if (browser->GetHost()->GetRuntimeStyle() != CEF_RUNTIME_STYLE_CHROME) {
          Fail(23);
          return;
        }
        const int id = browser->GetIdentifier();
        const auto tab = tabs_.find(id);
        if (tab == tabs_.end() || !tab->second.browser->IsSame(browser) ||
            !PositionTestWindow(browser->GetHost()->GetWindowHandle())) {
          Fail(40);
          return;
        }
        ++tab->second.document;
        trace_ += frame->GetURL() == entry_ ? "\nentry" : "\npage";
        if (frame->GetURL() == page_ && stage_ == Start) {
          // Only A exists in the normal strip during the close-veto test.
          // The challenge must independently identify this same object.
          second_ = id;
          stage_ = EditingFirst;
          frame->ExecuteJavaScript(
              "onkeydown=e=>{if(!e.isTrusted)return;"
              "if(e.key==='r'){onbeforeunload=event=>{event.preventDefault();"
              "event.returnValue=true};console.info('armed')}"
              "if(e.key==='v'){onbeforeunload=null;onkeydown=null;"
              "console.info('vetoed')}};console.info('installed')", page_, 0);
        }
      }
    } else if (frame->IsMain() && frame->GetURL() == Fixture()) {
      const auto tab = tabs_.find(browser->GetIdentifier());
      if (tab == tabs_.end() || tab->second.loaded) {
        Fail(32);
      } else {
        tab->second.loaded = true;
        Ready(browser, tab->second);
      }
    }
  }
  bool OnConsoleMessage(CefRefPtr<CefBrowser> browser,
                        cef_log_severity_t,
                        const CefString& message,
                        const CefString&,
                        int) override {
    // Test synchronization in the script-free fixture only. No console
    // message supplies an identity, command target or challenge answer.
    if (entry_.empty() || browser->GetIdentifier() != second_ ||
        !browser->GetMainFrame() || browser->GetMainFrame()->GetURL() != page_) {
      return false;
    }
    if (stage_ == EditingFirst && message == "installed") {
      trace_ += "\ninstalled";
      SendTestKey();
    } else if (stage_ == EditingFirst && message == "armed") {
      trace_ += "\narmed";
      stage_ = AwaitVeto;
      CefPostTask(TID_UI, base::BindOnce(&CefBrowserHost::CloseBrowser,
                                         browser->GetHost(), false));
    } else if (stage_ == CheckingVeto && message == "vetoed") {
      trace_ += "\nretained A";
      stage_ = Duplicating;
    }
    return true;
  }
  void OnTitleChange(CefRefPtr<CefBrowser> browser,
                     const CefString& title) override {
    if (!entry_.empty()) {
      return;
    }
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
    if (!entry_.empty() && !reload && browser->GetIdentifier() == second_ &&
        stage_ == AwaitVeto) {
      trace_ += "\nveto " + std::to_string(second_);
      stage_ = CheckingVeto;
      callback->Continue(false, CefString());
      SendTestKey();
    } else if (reload || browser->GetIdentifier() != first_ ||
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
    const auto tab = tabs_.find(id);
    if (!entry_.empty() && tab != tabs_.end() &&
        (!tab->second.restricted || !tab->second.browser->IsSame(browser))) {
      Fail(21);
    }
    if (!tabs_.erase(id)) {
      Fail(34);
    } else if (!entry_.empty()) {
      trace_ += "\nclosed " + std::to_string(id);
      retired_.insert(id);
      if (tabs_.empty() && stage_ != Failed) {
        result_ = 0;
      }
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
  void SendTestKey() {
    const auto browser = CefBrowserHost::GetBrowserByIdentifier(second_);
    if (!browser || !browser->GetMainFrame() ||
        browser->GetMainFrame()->GetURL() != page_ ||
        (stage_ != EditingFirst && stage_ != CheckingVeto)) {
      return;
    }
    if (stage_ == EditingFirst) {
      Key(browser, CEF_DOM_CODE_US_R, 'r');
    } else {
      Key(browser, CEF_DOM_CODE_US_V, 'v');
    }
    // A native key can arrive before the first compositor frame is ready.
    // Stop trying as soon as the document acknowledges it or the trial ends.
    CefPostDelayedTask(TID_UI, base::BindOnce(&Control::SendTestKey, this), 250);
  }
  bool AllowedPage(const CefString& url) const {
    return entry_.empty() ? url == Fixture() : url == entry_ || url == page_;
  }

  // The harness can request a complete sample, never a caller-selected tab.
  // Publish the expected answers outside the page, under this launch's root.
  // No native IDs, request handles or inventory order go into the DOM.
  bool Challenge(const std::string& sample) {
    if (tabs_.empty() || tabs_.size() > 3 || round_ >= 11) {
      return false;
    }
    for (int id : retired_) {
      const auto browser = CefBrowserHost::GetBrowserByIdentifier(id);
      if (browser && browser->IsValid()) {
        return false;
      }
    }
    std::string receipt = profile_ + " " + sample;
    std::map<int, std::string> challenges;
    for (const auto& [id, tab] : tabs_) {
      const auto browser = CefBrowserHost::GetBrowserByIdentifier(id);
      if (!browser || !browser->IsValid() || !browser->IsSame(tab.browser) ||
          !tab.restricted || !tab.document || !browser->GetMainFrame() ||
          !AllowedPage(browser->GetMainFrame()->GetURL()) ||
          !browser->GetHost()->GetRequestContext()->IsSharingWith(
              CefRequestContext::GetGlobalContext())) {
        return false;
      }
      // Both regular windows stay open across transfer and replacement.
      // Keep OS handles private, with stable local labels for this launch.
      const auto root = OwnedRoot(browser->GetHost()->GetWindowHandle());
      if (!root) {
        return false;
      }
      roots_.try_emplace(root, roots_.size() + 1);
      unsigned char bytes[16];
      if (!RandomChallenge(bytes)) {
        return false;
      }
      constexpr char hex[] = "0123456789abcdef";
      auto& nonce = challenges[id];
      for (const auto byte : bytes) {
        nonce += hex[byte >> 4];
        nonce += hex[byte & 15];
      }
      receipt += "\n" + std::to_string(id) + " " + std::to_string(tab.document) +
                 " " + std::to_string(roots_.at(root)) + " " + nonce;
    }
    const auto path = directory_ / (sample + ".native");
    if (std::filesystem::exists(path)) {
      return false;
    }
    std::ofstream out(path, std::ios::binary);
    out << receipt;
    out.close();
    if (!out) {
      return false;
    }
    ++round_;
    trace_ += "\nsample " + std::to_string(round_);
    for (const auto& [id, nonce] : challenges) {
      const auto frame = tabs_.at(id).browser->GetMainFrame();
      frame->ExecuteJavaScript(
          "if(!document.documentElement.hasAttribute('data-challenge'))"
          "document.documentElement.setAttribute('data-challenge','" + nonce +
              "')", frame->GetURL(), 0);
    }
    return true;
  }

  bool Reorder() {
    const auto target = tabs_.find(second_);
    if (round_ != 2 || target == tabs_.end() || tabs_.size() != 2) {
      return false;
    }
    const auto host = target->second.browser->GetHost();
    const int command = cef_id_for_command_id_name("IDC_MOVE_TAB_NEXT");
    if (command < 0 || !host->CanExecuteChromeCommand(command)) {
      return false;
    }
    reordered_ = true;
    trace_ += "\nreorder " + std::to_string(second_);
    host->ExecuteChromeCommand(command, CEF_WOD_CURRENT_TAB);
    return true;
  }

  void FinishProbe() {
    if (tabs_.empty() || stage_ == Failed) {
      return;
    }
    if (!std::filesystem::exists(directory_ / "finished")) {
      const auto sample = run_ + "-" + std::to_string(round_ + 1);
      // In the combined trial the first proof includes the veto survivor.
      // The independent profile trial only loads the bootstrap document.
      if ((stage_ == Duplicating || stage_ == Start) &&
          std::filesystem::exists(directory_ / (sample + ".request")) &&
          !Challenge(sample)) {
        Fail(44);
        return;
      }
      if (!reordered_ && std::filesystem::exists(directory_ / "reorder") &&
          !Reorder()) {
        Fail(45);
        return;
      }
      CefPostDelayedTask(TID_UI, base::BindOnce(&Control::FinishProbe, this), 50);
      return;
    }
    for (const auto& entry : tabs_) {
      const auto browser = CefBrowserHost::GetBrowserByIdentifier(entry.first);
      if (browser) {
        CefPostTask(TID_UI, base::BindOnce(&CefBrowserHost::CloseBrowser,
                                           browser->GetHost(), false));
      }
    }
  }
  std::filesystem::path directory_;
  std::string entry_;
  std::string page_;
  std::string endpoint_;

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
    CefRefPtr<CefBrowser> browser;
    int document = 0;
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
      const auto topology = CompareWindows(window, other);
      if (!topology) {
        Fail(40);
        return;
      }
      trace_ += topology;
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
  std::string profile_;
  std::string run_;
  std::set<int> created_;
  std::set<int> retired_;
  std::map<uintptr_t, size_t> roots_;
  int round_ = 0;
  bool reordered_ = false;
  std::map<int, Tab> tabs_;
  Stage stage_ = Start;
  int result_ = 24;
  IMPLEMENT_REFCOUNTING(Control);
};

}  // namespace
