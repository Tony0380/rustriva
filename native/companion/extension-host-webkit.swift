import AppKit
import WebKit

@main
@MainActor
struct ExtensionHostProbe {
    private enum Failure: Error {
        case invalidArguments
        case loadContext
        case dataStore
        case loadBackground
        case windowUnavailable
        case navigatePage
        case pageScript
        case runtimeUnavailable
        case messageFailed
        case replyInvalid
        case replyTimeout
        case unloadContext
    }

    @MainActor
    private final class Navigation: NSObject, WKNavigationDelegate {
        var failed = false

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!,
                     withError error: any Error) {
            failed = true
        }

        func webView(_ webView: WKWebView, didFail navigation: WKNavigation!,
                     withError error: any Error) {
            failed = true
        }
    }

    static func main() async {
        do {
            try await run()
        } catch {
            let stage = (error as? Failure).map { String(describing: $0) } ?? "native host"
            print("WKWebView extension fixture failed at \(stage)")
            exit(1)
        }
    }

    private static func run() async throws {
        let args = CommandLine.arguments
        guard args.count == 5 else { throw Failure.invalidArguments }
        let root = URL(fileURLWithPath: args[1], isDirectory: true)
        NSApplication.shared.setActivationPolicy(.accessory)
        NSApplication.shared.finishLaunching()
        let options = WKWebExtensionController.Configuration.nonPersistent()
        let web = WKWebViewConfiguration()
        let store = WKWebsiteDataStore.nonPersistent()
        web.websiteDataStore = store
        options.defaultWebsiteDataStore = store
        options.webViewConfiguration = web
        let controller = WKWebExtensionController(configuration: options)
        guard !controller.configuration.isPersistent,
              controller.configuration.defaultWebsiteDataStore === store else {
            throw Failure.dataStore
        }
        for (index, version) in ["1.0.0", "1.0.1"].enumerated() {
            let challenge = args[3 + index]
            guard challenge.count == 32, challenge.allSatisfy({ $0.isASCII && $0.isHexDigit }),
                  args[3] != args[4] else {
                throw Failure.invalidArguments
            }
            let resources = root.appendingPathComponent("fixture-\(index)", isDirectory: true)
            let fixture = try await WKWebExtension(resourceBaseURL: resources)
            let context = WKWebExtensionContext(for: fixture)
            context.uniqueIdentifier = "org.rustriva.extension-host-probe"
            context.baseURL = URL(string: "webkit-extension://rustriva-extension-host-probe/")!
            // This controller owns only empty disposable storage. Explicitly
            // admit its synthetic nonpersistent view without granting any
            // site permissions or using a default profile.
            context.hasAccessToPrivateData = true
            try controller.load(context)
            guard controller.extensionContexts == [context], let configuration = context.webViewConfiguration else {
                throw Failure.loadContext
            }
            guard configuration.websiteDataStore === store, !store.isPersistent else {
                throw Failure.dataStore
            }
            print("WKWebView local fixture \(version), isolated context loaded")
            do {
                try await context.loadBackgroundContent()
            } catch {
                throw Failure.loadBackground
            }
            print("WKWebView local fixture \(version), background ready")
            let address = context.baseURL.appendingPathComponent("probe.html")
            var components = URLComponents(url: address, resolvingAgainstBaseURL: false)!
            components.fragment = challenge
            let page = components.url!
            let view = WKWebView(frame: NSRect(x: 0, y: 0, width: 640, height: 480),
                                 configuration: configuration)
            let window = NSWindow(contentRect: view.frame, styleMask: [.titled],
                                  backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.title = "Local extension probe"
            window.contentView = view
            window.makeKeyAndOrderFront(nil)
            defer { window.close() }
            guard window.isVisible, view.window === window else {
                throw Failure.windowUnavailable
            }
            let navigation = Navigation()
            view.navigationDelegate = navigation
            guard view.load(URLRequest(url: page)) != nil else { throw Failure.navigatePage }
            let deadline = ContinuousClock.now + .seconds(10)
            let expected = "worker:\(version):\(challenge)"
            while view.url != page || view.title != expected {
                if navigation.failed { throw Failure.navigatePage }
                switch view.title {
                case "worker-runtime-unavailable": throw Failure.runtimeUnavailable
                case "worker-message-failed": throw Failure.messageFailed
                case "worker-reply-invalid": throw Failure.replyInvalid
                default: break
                }
                guard ContinuousClock.now < deadline else {
                    if view.url != page { throw Failure.navigatePage }
                    if view.title == "worker-request-pending" { throw Failure.replyTimeout }
                    throw Failure.pageScript
                }
                try await Task.sleep(for: .milliseconds(100))
            }
            print("WKWebView local fixture \(version), service worker replied")
            try controller.unload(context)
            guard controller.extensionContexts.isEmpty else { throw Failure.unloadContext }
        }
        print("PASS WKWebView local MV3 fixture unloaded")
    }
}
