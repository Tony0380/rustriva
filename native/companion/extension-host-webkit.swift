import AppKit
import WebKit

@main
@MainActor
struct ExtensionHostProbe {
    private enum Failure: Error {
        case invalidArguments
        case loadContext
        case observeWorker
        case unloadContext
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
        NSApplication.shared.setActivationPolicy(.prohibited)
        let options = WKWebExtensionController.Configuration.nonPersistent()
        let web = WKWebViewConfiguration()
        web.websiteDataStore = .nonPersistent()
        options.webViewConfiguration = web
        let controller = WKWebExtensionController(configuration: options)
        for (index, version) in ["1.0.0", "1.0.1"].enumerated() {
            let challenge = args[3 + index]
            guard challenge.count == 32, challenge.allSatisfy({ $0.isASCII && $0.isHexDigit }) else {
                throw Failure.invalidArguments
            }
            let resources = root.appendingPathComponent("fixture-\(index)", isDirectory: true)
            let fixture = try await WKWebExtension(resourceBaseURL: resources)
            let context = WKWebExtensionContext(for: fixture)
            context.uniqueIdentifier = "org.rustriva.extension-host-probe"
            context.baseURL = URL(string: "webkit-extension://rustriva-extension-host-probe/")!
            try controller.load(context)
            guard controller.extensionContexts == [context], let configuration = context.webViewConfiguration else {
                throw Failure.loadContext
            }
            let address = context.baseURL.appendingPathComponent("probe.html")
            var components = URLComponents(url: address, resolvingAgainstBaseURL: false)!
            components.fragment = challenge
            let page = components.url!
            let view = WKWebView(frame: .zero, configuration: configuration)
            guard view.load(URLRequest(url: page)) != nil else { throw Failure.observeWorker }
            let deadline = ContinuousClock.now + .seconds(10)
            let expected = "worker:\(version):\(challenge)"
            while view.url != page || view.title != expected {
                guard ContinuousClock.now < deadline, view.title != "worker-message-failed" else {
                    throw Failure.observeWorker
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
