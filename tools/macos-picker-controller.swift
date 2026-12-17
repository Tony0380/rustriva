import AppKit
import ApplicationServices
import CoreGraphics
import Darwin

private enum Stop: String, Error {
    case aquaUnavailable = "aqua-unavailable"
    case accessibilityUnavailable = "accessibility-unavailable"
    case targetedInputUnavailable = "targeted-input-unavailable"
    case isolation, launch, window, sheet, control, timeout, action, result, cleanup
    case nativeProcessUnavailable = "native-process-unavailable"
    case nativeExecutableUnavailable = "native-executable-unavailable"
    case nativeExecutableMismatch = "native-executable-mismatch"
    case nativeCreationChanged = "native-creation-changed"
    case appUnregistered = "app-not-registered"
    case appExecutableUnavailable = "app-executable-unavailable"
    case appExecutableMismatch = "app-executable-mismatch"
    case appLaunchDateChanged = "app-launch-date-changed"
    case appLaunchDateLost = "app-launch-date-lost"
    case processExited = "process-exited"
    case fixtureSignal = "fixture-signal"
    case unexpectedFixtureFile = "unexpected-fixture-file"
    case unexpectedFixtureCancel = "unexpected-fixture-cancel"
    case unexpectedFixtureAccept = "unexpected-fixture-accept"
    case foregroundLost = "foreground-lost"
    case initialActivation = "initial-activation"
    case initialForeground = "initial-foreground"
    case initialKeyWindow = "initial-key-window"
    case panelAuthorization = "panel-authorization"
    case panelForegroundLost = "panel-foreground-lost"
    case fixtureCloseHandshake = "fixture-close-handshake"
    case folderRecipient = "folder-recipient"
    case folderNoTransition = "folder-no-transition"
    case folderFocusUnchanged = "folder-focus-unchanged"
    case folderOutsideScope = "folder-outside-scope"
    case folderSelectorAmbiguous = "folder-selector-ambiguous"
    case fixtureFolder = "fixture-folder"
    case collisionUnverified = "collision-unverified"
}

private enum FixtureExit: Int32 {
    case wrongFile = 64
    case unexpectedCancel
    case unexpectedAccept
    case aqua
    case window
    case activation
    case sheet
    case result
    case foreground
    case keyWindow
    case authorization
    case openingForeground
    case lostForeground
    case closeHandshake
    case initialFolder

    var reason: Stop {
        switch self {
        case .wrongFile: return .unexpectedFixtureFile
        case .unexpectedCancel: return .unexpectedFixtureCancel
        case .unexpectedAccept: return .unexpectedFixtureAccept
        case .result: return .result
        case .aqua: return .aquaUnavailable
        case .window: return .window
        case .activation: return .initialActivation
        case .sheet: return .sheet
        case .foreground: return .initialForeground
        case .keyWindow: return .initialKeyWindow
        case .authorization: return .panelAuthorization
        case .openingForeground: return .panelForegroundLost
        case .lostForeground: return .foregroundLost
        case .closeHandshake: return .fixtureCloseHandshake
        case .initialFolder: return .fixtureFolder
        }
    }

    init(_ reason: Stop) {
        switch reason {
        case .aquaUnavailable: self = .aqua
        case .window: self = .window
        case .initialActivation: self = .activation
        case .sheet: self = .sheet
        case .initialForeground: self = .foreground
        case .initialKeyWindow: self = .keyWindow
        case .panelAuthorization: self = .authorization
        case .panelForegroundLost: self = .openingForeground
        case .foregroundLost: self = .lostForeground
        case .fixtureCloseHandshake: self = .closeHandshake
        case .fixtureFolder: self = .initialFolder
        default: self = .result
        }
    }
}

private enum FixtureStage: String, CaseIterable {
    case started
    case windowReady = "window-ready"
    case keyWindowReady = "key-window-ready"
    case panelRequested = "panel-requested"
    case panelVisible = "panel-visible"
    case panelResponded = "panel-responded"
    case windowClosed = "window-closed"

    func report() {
        FileHandle.standardOutput.write(Data((rawValue + "\n").utf8))
    }

    static func last(_ pipe: Pipe) -> FixtureStage? {
        try? pipe.fileHandleForWriting.close()
        guard let bytes = try? pipe.fileHandleForReading.read(upToCount: 128),
              let text = String(data: bytes, encoding: .ascii),
              text.hasSuffix("\n") else { return nil }
        let announced = text.split(separator: "\n").map(String.init)
        // Accept only the fixed staged prefix emitted by the exact owned fixture.
        guard announced == allCases.prefix(announced.count).map(\.rawValue),
              let lastName = announced.last else { return nil }
        return Self(rawValue: lastName)
    }
}

private struct AppKitFailure: Error {
    let panel: String
    let selection: String
    let reason: Stop
    let stage: FixtureStage?
    let picker: PickerObservation?
}

private enum PickerStage: String {
    case initialFocus = "initial-focus"
    case folderShortcut = "folder-shortcut"
    case folderSelector = "folder-selector"
    case folderConfirm = "folder-confirm"
    case folderLocation = "folder-location"
    case fileSelection = "file-selection"
    case finalButton = "final-button"
    case panelDismissal = "panel-dismissal"
    case closeWindow = "close-window"
}

private enum CloseAXResult: String {
    case success, unavailable, unsupported, denied, failed, other

    init(_ result: AXError) {
        switch result {
        case .success: self = .success
        case .cannotComplete, .invalidUIElement: self = .unavailable
        case .actionUnsupported, .notImplemented: self = .unsupported
        case .apiDisabled: self = .denied
        case .failure: self = .failed
        default: self = .other
        }
    }
}

private struct PickerObservation {
    let stage: PickerStage
    let role: String
    let scope: String
    let count: Int
    let ax: CloseAXResult?
    let navigation: FolderNavigation?

    var status: String {
        "picker-stage=\(stage.rawValue) role=\(role) scope=\(scope) count=\(count)"
            + (ax.map { " ax=\($0.rawValue)" } ?? "")
            + (navigation.map { " \($0.status)" } ?? "")
    }
}

private enum AXRecipient: String {
    case owned, other, unread
}

private struct FolderNavigation {
    enum Focus: String { case same, changed, absent, outside }
    let treeChanged: Bool
    let focus: Focus
    let fields: Int
    let overlays: Int
    let recipient: AXRecipient
    let directoryEntries: Int
    let directoryAction: DirectoryAction

    var status: String {
        "tree=\(treeChanged ? "changed" : "same") focus=\(focus.rawValue) fields=\(min(2, fields))"
            + " overlays=\(min(2, overlays)) recipient=\(recipient.rawValue)"
            + " entries=\(min(2, directoryEntries)) entry-action=\(directoryAction.rawValue)"
    }

    var rejection: Stop {
        if focus == .outside { return .folderOutsideScope }
        if focus == .same { return treeChanged ? .folderFocusUnchanged : .folderNoTransition }
        return .folderSelectorAmbiguous
    }
}

private enum DirectoryAction: String {
    case unread, absent, ambiguous, press, unsupported
}

private enum DirectoryCheckpoint: String, CaseIterable, Hashable {
    case initial, selecting, confirming

    func file(_ gate: URL, result: String) -> URL {
        gate.appendingPathComponent("directory-\(rawValue)-\(result)")
    }
}

private struct PickerFailure: Error {
    let reason: Stop
    let observation: PickerObservation
}

private struct FileIdentity: Equatable {
    let device: dev_t
    let inode: ino_t

    init(_ info: stat) throws {
        try require(info.st_mode & mode_t(S_IFMT) == mode_t(S_IFREG), .nativeExecutableUnavailable)
        device = info.st_dev
        inode = info.st_ino
    }

    static func held(_ file: FileHandle) throws -> FileIdentity {
        var info = stat()
        try require(fstat(file.fileDescriptor, &info) == 0, .nativeExecutableUnavailable)
        return try FileIdentity(info)
    }

    static func at(_ url: URL) throws -> FileIdentity {
        var info = stat()
        let result = url.withUnsafeFileSystemRepresentation { path in
            path.map { lstat($0, &info) } ?? -1
        }
        try require(result == 0, .nativeExecutableUnavailable)
        return try FileIdentity(info)
    }
}

private struct Creation: Equatable {
    let seconds: UInt64
    let micros: UInt64

    init(pid: pid_t) throws {
        var info = proc_bsdinfo()
        let count = Int32(MemoryLayout<proc_bsdinfo>.size)
        try require(proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, count) == count,
                    .nativeProcessUnavailable)
        try require(info.pbi_ppid == UInt32(getpid()) && info.pbi_pid == UInt32(pid)
                    && info.pbi_uid == getuid() && info.pbi_start_tvsec > 0
                    && info.pbi_start_tvusec < 1_000_000, .nativeCreationChanged)
        seconds = info.pbi_start_tvsec
        micros = info.pbi_start_tvusec
    }
}

private func nativeExecutable(_ pid: pid_t) throws -> URL {
    // Darwin defines PROC_PIDPATHINFO_MAXSIZE as four times MAXPATHLEN.
    // Swift imports PATH_MAX, the Darwin value of MAXPATHLEN.
    var buffer = [CChar](repeating: 0, count: 4 * Int(PATH_MAX))
    let length = buffer.withUnsafeMutableBytes {
        proc_pidpath(pid, $0.baseAddress, UInt32($0.count))
    }
    try require(length > 0 && Int(length) < buffer.count && buffer[Int(length)] == 0,
                .nativeExecutableUnavailable)
    guard let path = buffer.withUnsafeBufferPointer({ String(validatingUTF8: $0.baseAddress!) }),
          path.hasPrefix("/") else { throw Stop.nativeExecutableUnavailable }
    return URL(fileURLWithPath: path).resolvingSymlinksInPath()
}

private func require(_ value: Bool, _ failure: Stop) throws {
    if !value { throw failure }
}

private func aqua() throws {
    guard let session = CGSessionCopyCurrentDictionary() as? [String: Any],
          session[kCGSessionOnConsoleKey] as? Bool == true,
          session[kCGSessionLoginDoneKey] as? Bool == true,
          session[kCGSessionUserIDKey] as? UInt32 == getuid() else {
        throw Stop.aquaUnavailable
    }
}

private func beforeInput() throws {
    try aqua()
    try require(AXIsProcessTrusted(), .accessibilityUnavailable)
    try require(CGPreflightPostEventAccess(), .targetedInputUnavailable)
}

private func markPanelGate(_ url: URL) throws {
    let result = url.withUnsafeFileSystemRepresentation { path in
        path.map { mkdir($0, mode_t(0o700)) } ?? -1
    }
    try require(result == 0, .panelAuthorization)
}

private func hasPanelGate(_ url: URL) throws -> Bool {
    guard FileManager.default.fileExists(atPath: url.path) else { return false }
    let marker = try? url.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
    try require(marker?.isDirectory == true && marker?.isSymbolicLink == false, .panelAuthorization)
    return true
}

private func until<T>(_ limit: Double, _ failure: Stop, _ get: () throws -> T?) throws -> T {
    let deadline = ProcessInfo.processInfo.systemUptime + limit
    repeat {
        if let result = try get() { return result }
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.05))
    } while ProcessInfo.processInfo.systemUptime < deadline
    throw failure
}

private func value(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
    var result: CFTypeRef?
    return AXUIElementCopyAttributeValue(element, attribute as CFString, &result) == .success ? result : nil
}

private func reference(_ element: AXUIElement, _ attribute: String) -> AXUIElement? {
    guard let result = value(element, attribute), CFGetTypeID(result) == AXUIElementGetTypeID() else {
        return nil
    }
    return (result as! AXUIElement)
}

private func elements(_ element: AXUIElement, _ attribute: String) -> [AXUIElement] {
    value(element, attribute) as? [AXUIElement] ?? []
}

private func string(_ element: AXUIElement, _ attribute: String) -> String? {
    value(element, attribute) as? String
}

private func settable(_ element: AXUIElement, _ attribute: String) -> Bool {
    var writable = DarwinBoolean(false)
    return AXUIElementIsAttributeSettable(element, attribute as CFString, &writable) == .success
        && writable.boolValue
}

private func fileURL(_ element: AXUIElement, _ attribute: String) -> URL? {
    let raw = value(element, attribute)
    guard let url = raw as? URL ?? (raw as? String).flatMap({ URL(string: $0) }), url.isFileURL else {
        return nil
    }
    return url.standardizedFileURL
}

private func matches(_ element: AXUIElement, _ name: String) -> Bool {
    [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute].contains {
        string(element, $0) == name
    }
}

private func below(_ element: AXUIElement, _ ancestor: AXUIElement) -> Bool {
    var current = element
    for _ in 0..<32 {
        if CFEqual(current, ancestor) { return true }
        guard let parent = reference(current, kAXParentAttribute), !CFEqual(parent, current) else {
            return false
        }
        current = parent
    }
    return false
}

private func descendants(_ element: AXUIElement) throws -> [AXUIElement] {
    var pending = [element]
    var result = [AXUIElement]()
    while let next = pending.popLast() {
        try require(result.count < 768 && pending.count < 768, .control)
        result.append(next)
        pending.append(contentsOf: elements(next, kAXChildrenAttribute))
    }
    return result
}

private final class UI {
    let process: Process
    let executable: URL
    let app: AXUIElement
    let file: FileHandle
    let image: FileIdentity
    let fixture: Bool
    private var creation: Creation?
    private var appLaunchDate: Date?
    private var awaitingFixturePanel = false
    private(set) var pickerObservation: PickerObservation?

    init(process: Process, executable: URL, file: FileHandle, image: FileIdentity, fixture: Bool) {
        self.process = process
        self.executable = executable
        self.file = file
        self.image = image
        self.fixture = fixture
        app = AXUIElementCreateApplication(process.processIdentifier)
    }

    var pid: pid_t { process.processIdentifier }

    func exitFailure() -> Stop {
        if fixture {
            if process.terminationReason == .uncaughtSignal { return .fixtureSignal }
            if let event = FixtureExit(rawValue: process.terminationStatus) { return event.reason }
        }
        return .processExited
    }

    func runningApp() throws -> NSRunningApplication? {
        do {
            if !process.isRunning { throw exitFailure() }
            let current = try Creation(pid: pid)
            let path = try nativeExecutable(pid)
            try require(path == executable, .nativeExecutableMismatch)
            let observed = try FileIdentity.at(path)
            let retained = try FileIdentity.held(file)
            try require(observed == image && retained == image,
                        .nativeExecutableMismatch)
            let again = try Creation(pid: pid)
            try require(again == current && (creation == nil || creation == current), .nativeCreationChanged)
            creation = current
            guard let running = NSRunningApplication(processIdentifier: pid) else { throw Stop.appUnregistered }
            guard let url = running.executableURL?.resolvingSymlinksInPath() else {
                throw Stop.appExecutableUnavailable
            }
            try require(url == path, .appExecutableMismatch)
            let providerImage = try FileIdentity.at(url)
            try require(providerImage == image, .appExecutableMismatch)
            if let date = appLaunchDate {
                guard let observedDate = running.launchDate else { throw Stop.appLaunchDateLost }
                try require(observedDate == date, .appLaunchDateChanged)
            } else {
                // The retained child and kernel creation timestamp remain authoritative.
                appLaunchDate = running.launchDate
            }
            return running.isFinishedLaunching ? running : nil
        } catch {
            if !process.isRunning { throw exitFailure() }
            throw error
        }
    }

    func readyApp() throws -> NSRunningApplication {
        var transient: Stop = .launch
        do {
            return try until(6, .launch) {
                do {
                    if let app = try runningApp() { return app }
                    transient = .launch
                } catch let reason as Stop where [.nativeProcessUnavailable, .nativeExecutableUnavailable,
                                                   .appUnregistered, .appExecutableUnavailable].contains(reason) {
                    transient = reason
                }
                return nil
            }
        } catch Stop.launch {
            if !process.isRunning { throw exitFailure() }
            throw transient
        }
    }

    func frontmost() throws -> Bool {
        guard let running = try runningApp() else { throw Stop.launch }
        return running.isActive && NSWorkspace.shared.frontmostApplication?.processIdentifier == pid
    }

    func foreground() throws {
        try require(try frontmost(), awaitingFixturePanel ? .panelForegroundLost : .foregroundLost)
    }

    func exactKeyWindow(_ window: AXUIElement) -> Bool {
        guard let focused = reference(app, kAXFocusedWindowAttribute) else { return false }
        return CFEqual(focused, window) && below(focused, window)
    }

    func authorizeFixturePanel(_ gate: URL, window: AXUIElement) throws {
        _ = try until(3, .initialKeyWindow) {
            try foreground()
            return exactKeyWindow(window) ? true : nil as Bool?
        }
        try beforeInput()
        try require(try attachedSheets(window).isEmpty, .sheet)
        try require(exactKeyWindow(window), .initialKeyWindow)
        try foreground()
        awaitingFixturePanel = true
        do {
            // The fresh private directory appears atomically to the waiting fixture.
            try markPanelGate(gate)
        } catch {
            if !process.isRunning { throw exitFailure() }
            throw Stop.panelAuthorization
        }
        let attached = gate.appendingPathComponent("attached")
        _ = try until(5, .sheet) {
            try foreground()
            return try hasPanelGate(attached) ? true : nil as Bool?
        }
    }

    func focusedWindow(_ window: AXUIElement) throws {
        try foreground()
        guard let focused = reference(app, kAXFocusedWindowAttribute), below(focused, window) else {
            throw Stop.window
        }
    }

    func readyWindow() throws -> AXUIElement {
        return try until(3, .window) {
            guard let running = try runningApp(), running.isFinishedLaunching,
                  running.activationPolicy == .regular, !running.isHidden else { return nil }
            let windows = elements(app, kAXWindowsAttribute).filter {
                string($0, kAXRoleAttribute) == kAXWindowRole &&
                    string($0, kAXSubroleAttribute) == kAXStandardWindowSubrole &&
                    value($0, kAXMinimizedAttribute) as? Bool == false
            }
            try require(windows.count <= 1, .window)
            return windows.first
        }
    }

    func attachedSheets(_ window: AXUIElement) throws -> [AXUIElement] {
        try foreground()
        return try sheetChildren(window)
    }

    func sheetChildren(_ parent: AXUIElement) throws -> [AXUIElement] {
        guard let children = value(parent, kAXChildrenAttribute) as? [AXUIElement] else {
            throw Stop.sheet
        }
        let sheets = try children.filter {
            guard let role = string($0, kAXRoleAttribute) else { throw Stop.sheet }
            try require(role != kAXWindowRole && role != "AXDialog", .sheet)
            return role == kAXSheetRole
        }
        try require(sheets.count <= 1 && sheets.allSatisfy {
            below($0, parent)
        }, .sheet)
        return sheets
    }

    func click(_ root: AXUIElement, _ control: AXUIElement, _ window: AXUIElement) throws {
        try focusedWindow(window)
        try require(recipient(window) == .owned && recipient(root) == .owned && recipient(control) == .owned
                    && below(root, window) && below(control, root)
                    && value(control, kAXEnabledAttribute) as? Bool == true, .control)
        try require(AXUIElementPerformAction(control, kAXPressAction as CFString) == .success, .action)
    }

    func named(_ name: String, role: String, in root: AXUIElement) throws -> AXUIElement {
        try until(6, .control) {
            try foreground()
            let found = try descendants(root).filter {
                string($0, kAXRoleAttribute) == role && matches($0, name) && below($0, root)
            }
            try require(found.count <= 1, .control)
            return found.first
        }
    }

    func button(_ name: String, window: AXUIElement) throws {
        try require(attachedSheets(window).isEmpty, .sheet)
        let button = try named(name, role: kAXButtonRole, in: window)
        try require(attachedSheets(window).isEmpty, .sheet)
        try click(window, button, window)
    }

    func focus(_ name: String, window: AXUIElement) throws {
        let control = try named(name, role: kAXButtonRole, in: window)
        _ = try until(5, .control) {
            try foreground()
            return reference(app, kAXFocusedUIElementAttribute).map { CFEqual($0, control) } == true
                ? true : nil as Bool?
        }
    }

    func panel(_ message: String, window: AXUIElement) throws -> AXUIElement {
        try until(8, .sheet) {
            guard let sheet = try attachedSheets(window).first else { return nil }
            let label = try descendants(sheet).contains {
                string($0, kAXRoleAttribute) == kAXStaticTextRole && matches($0, message)
            }
            return label || matches(sheet, message) ? sheet : nil
        }
    }

    func samePanel(_ sheet: AXUIElement, window: AXUIElement) throws {
        let current = try attachedSheets(window)
        try require(current.count == 1 && CFEqual(current[0], sheet), .sheet)
    }

    private func observePicker(_ stage: PickerStage, _ element: AXUIElement?,
                               in sheet: AXUIElement, count: Int, navigation: FolderNavigation? = nil) {
        let role: String
        switch element.flatMap({ string($0, kAXRoleAttribute) }) {
        case "AXSheet": role = "sheet"
        case "AXWindow": role = "window"
        case "AXPopover", "AXDialog": role = "overlay"
        case "AXTextField": role = "text-field"
        case "AXComboBox": role = "combo-box"
        case "AXRow": role = "row"
        case "AXCell": role = "cell"
        case "AXIcon", "AXListItem": role = "item"
        case "AXButton": role = "button"
        case "AXOutline", "AXList", "AXTable": role = "list"
        case "AXPathControl": role = "path"
        case nil: role = element == nil ? "absent" : "other"
        default: role = "other"
        }
        let scope = element.map { below($0, sheet) ? "owned" : "outside" } ?? "absent"
        pickerObservation = PickerObservation(stage: stage, role: role, scope: scope, count: min(2, count),
                                              ax: nil, navigation: navigation)
    }

    private func recipient(_ element: AXUIElement?) -> AXRecipient {
        guard let element else { return .unread }
        var owner: pid_t = 0
        guard AXUIElementGetPid(element, &owner) == .success && owner > 0 else { return .unread }
        return owner == pid ? .owned : .other
    }

    private func directoryActions(_ nodes: [AXUIElement], target: URL,
                                  in sheet: AXUIElement) -> (Int, DirectoryAction) {
        let rows = nodes.filter { node in
            recipient(node) == .owned && below(node, sheet)
                && [kAXRowRole, kAXCellRole, "AXIcon", "AXListItem"].contains(string(node, kAXRoleAttribute) ?? "")
                && fileURL(node, kAXURLAttribute)?.path == target.path
        }
        guard rows.count == 1 else { return (rows.count, rows.isEmpty ? .absent : .ambiguous) }
        var actions: CFArray?
        guard AXUIElementCopyActionNames(rows[0], &actions) == .success,
              let names = actions as? [String] else { return (1, .unread) }
        return (1, names.contains(kAXPressAction) ? .press : .unsupported)
    }

    private func attestFixtureDirectory(_ gate: URL?, _ checkpoint: DirectoryCheckpoint,
                                        in sheet: AXUIElement, window: AXUIElement) throws -> Bool {
        guard let gate else { return false }
        try samePanel(sheet, window: window)
        try markPanelGate(checkpoint.file(gate, result: "request"))
        return try until(3, .fixtureFolder) {
            try samePanel(sheet, window: window)
            let match = try hasPanelGate(checkpoint.file(gate, result: "match"))
            let other = try hasPanelGate(checkpoint.file(gate, result: "different"))
            try require(!(match && other), .fixtureFolder)
            return (match || other) ? match : nil
        }
    }

    func send(_ key: CGKeyCode, flags: CGEventFlags = [], focused: AXUIElement,
              within root: AXUIElement, window: AXUIElement) throws {
        try focusedWindow(window)
        try require(CGPreflightPostEventAccess(), .targetedInputUnavailable)
        try require(recipient(window) == .owned && recipient(root) == .owned && recipient(focused) == .owned,
                    .folderRecipient)
        try require(below(root, window) && below(focused, root)
                    && reference(app, kAXFocusedUIElementAttribute).map { CFEqual($0, focused) } == true,
                    .control)
        guard let down = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: true),
              let up = CGEvent(keyboardEventSource: nil, virtualKey: key, keyDown: false) else {
            throw Stop.action
        }
        down.flags = flags
        up.flags = flags
        down.postToPid(pid)
        up.postToPid(pid)
    }

    func set(_ text: String, on field: AXUIElement, in root: AXUIElement) throws {
        try foreground()
        try require(recipient(root) == .owned && recipient(field) == .owned, .folderRecipient)
        try require(below(field, root)
                    && reference(app, kAXFocusedUIElementAttribute).map { CFEqual($0, field) } == true, .control)
        try require(settable(field, kAXValueAttribute), .control)
        try require(AXUIElementSetAttributeValue(field, kAXValueAttribute as CFString, text as CFString) == .success
                    && string(field, kAXValueAttribute) == text, .action)
    }

    func folder(_ path: URL, panel sheet: AXUIElement, window: AXUIElement) throws {
        let focused: AXUIElement = try until(3, .control) {
            try samePanel(sheet, window: window)
            let current = reference(app, kAXFocusedUIElementAttribute)
            let owner = recipient(current)
            let scope = FolderNavigation(treeChanged: false, focus: current == nil ? .absent : .same,
                                         fields: 0, overlays: 0, recipient: owner,
                                         directoryEntries: 0, directoryAction: .unread)
            observePicker(.initialFocus, owner == .owned ? current : nil, in: sheet,
                          count: current == nil ? 0 : 1, navigation: scope)
            if current != nil { try require(owner == .owned, .folderRecipient) }
            guard let current, below(current, sheet) else { return nil }
            return current
        }
        func editable(_ element: AXUIElement) -> Bool {
            recipient(element) == .owned
                && [kAXTextFieldRole, kAXComboBoxRole].contains(string(element, kAXRoleAttribute) ?? "")
                && settable(element, kAXValueAttribute)
        }
        let overlayRoles = [kAXSheetRole, "AXPopover", "AXDialog"]
        func overlay(_ element: AXUIElement) -> Bool {
            recipient(element) == .owned && overlayRoles.contains(string(element, kAXRoleAttribute) ?? "")
        }
        let prior = try descendants(sheet)
        let previousWindows = elements(app, kAXWindowsAttribute)
        let (originalEntries, originalAction) = directoryActions(prior, target: path, in: sheet)
        var progress = FolderNavigation(treeChanged: false, focus: .same, fields: 0, overlays: 0,
                                        recipient: recipient(focused), directoryEntries: originalEntries,
                                        directoryAction: originalAction)
        observePicker(.folderShortcut, focused, in: sheet, count: 1, navigation: progress)
        try send(5, flags: [.maskCommand, .maskShift], focused: focused, within: sheet, window: window)
        let input: (AXUIElement, AXUIElement)
        do {
            input = try until(6, .folderSelectorAmbiguous) {
                try samePanel(sheet, window: window)
                let candidate = reference(app, kAXFocusedUIElementAttribute)
                let owner = recipient(candidate)
                let now = try descendants(sheet)
                // Compare exact AX objects in their observed order. No labels or paths are logged.
                let treeChanged = now.count != prior.count || !zip(now, prior).allSatisfy { CFEqual($0.0, $0.1) }
                let additions = now.filter { element in !prior.contains { CFEqual($0, element) } }
                let fields = additions.filter { editable($0) && below($0, sheet) }
                let overlays = additions.filter { overlay($0) && below($0, sheet) }
                let outside = elements(app, kAXWindowsAttribute).contains { element in
                    !previousWindows.contains { CFEqual($0, element) } && !below(element, sheet)
                }
                let focus: FolderNavigation.Focus
                if outside || candidate.map({ owner != .owned || !below($0, sheet) }) == true {
                    focus = .outside
                } else if let candidate {
                    focus = CFEqual(candidate, focused) ? .same : .changed
                } else {
                    focus = .absent
                }
                let (entries, action) = directoryActions(now, target: path, in: sheet)
                progress = FolderNavigation(treeChanged: treeChanged, focus: focus, fields: fields.count,
                                            overlays: overlays.count, recipient: owner,
                                            directoryEntries: entries, directoryAction: action)
                observePicker(.folderSelector, owner == .owned && focus != .outside ? candidate : nil, in: sheet,
                              count: candidate == nil ? 0 : 1, navigation: progress)
                try require(focus != .outside, .folderOutsideScope)
                guard let field = candidate, focus == .changed, fields.contains(where: { CFEqual(field, $0) })
                else { return nil }
                let containers = overlays.filter { below(field, $0) }
                try require(containers.count <= 1, .folderSelectorAmbiguous)
                if let container = containers.first {
                    try require(fields.filter { below($0, container) }.count == 1, .folderSelectorAmbiguous)
                    return (field, container)
                }
                // The inline form needs a single newly exposed field in the same sheet.
                return fields.count == 1 && overlays.isEmpty ? (field, sheet) : nil
            }
        } catch Stop.folderSelectorAmbiguous {
            throw progress.rejection
        }
        try set(path.path, on: input.0, in: input.1)
        observePicker(.folderConfirm, input.0, in: sheet, count: 1, navigation: progress)
        try send(36, focused: input.0, within: input.1, window: window)
        _ = try until(6, .sheet) {
            try samePanel(sheet, window: window)
            let current = reference(app, kAXFocusedUIElementAttribute)
            let owner = recipient(current)
            observePicker(.folderConfirm, owner == .owned ? current : nil, in: sheet,
                          count: current == nil ? 0 : 1, navigation: progress)
            guard let current, owner == .owned, below(current, sheet), !below(current, input.0)
            else { return nil as Bool? }
            if !CFEqual(input.1, sheet) { return !below(current, input.1) ? true : nil as Bool? }
            let closed = try !descendants(sheet).contains { CFEqual($0, input.0) }
            return closed ? true : nil as Bool?
        }
    }

    private func visibleFolder(_ sheet: AXUIElement) throws -> String? {
        let pathControls = try descendants(sheet).filter {
            string($0, kAXRoleAttribute) == "AXPathControl" && below($0, sheet)
        }
        let paths = Set(([sheet] + pathControls).flatMap {
            [fileURL($0, kAXURLAttribute), fileURL($0, kAXDocumentAttribute)].compactMap { $0?.path }
        })
        observePicker(.folderLocation, pathControls.first ?? sheet, in: sheet, count: paths.count)
        try require(paths.count <= 1, .control)
        return paths.first
    }

    private func fileItem(_ path: URL, in sheet: AXUIElement,
                          fixtureFolderMatches: Bool = false) throws -> AXUIElement? {
        let directory = path.deletingLastPathComponent().path
        let presented = try visibleFolder(sheet)
        if let presented, presented != directory { return nil }
        let folderKnown = presented == directory || (presented == nil && fixtureFolderMatches)
        let itemRoles = [kAXRowRole, kAXCellRole, "AXIcon", "AXListItem"]
        func itemMatches(_ item: AXUIElement) throws -> Bool {
            let labels = try descendants(item).filter { below($0, item) }
            let paths = Set(labels.compactMap { fileURL($0, kAXURLAttribute)?.path })
            if !paths.isEmpty { return paths == [path.path] }
            return folderKnown && labels.contains { matches($0, path.lastPathComponent) }
        }
        let items = try descendants(sheet).filter {
            itemRoles.contains(string($0, kAXRoleAttribute) ?? "") && below($0, sheet)
        }
        let matchingItems = try items.filter(itemMatches)
        let outermost = matchingItems.filter { child in
            !matchingItems.contains { parent in !CFEqual(parent, child) && below(child, parent) }
        }
        observePicker(.fileSelection, outermost.first, in: sheet, count: outermost.count)
        try require(outermost.count <= 1, .control)
        return outermost.first
    }

    private func selectionOwner(_ item: AXUIElement, in sheet: AXUIElement) -> (AXUIElement, String)? {
        var current = reference(item, kAXParentAttribute)
        for _ in 0..<12 {
            guard let element = current, !CFEqual(element, sheet), below(element, sheet) else { return nil }
            let role = string(element, kAXRoleAttribute)
            if [kAXOutlineRole, kAXTableRole].contains(role ?? ""),
               string(item, kAXRoleAttribute) == kAXRowRole, settable(element, kAXSelectedRowsAttribute) {
                return (element, kAXSelectedRowsAttribute)
            }
            if [kAXListRole, "AXLayoutArea"].contains(role ?? ""), settable(element, kAXSelectedChildrenAttribute) {
                return (element, kAXSelectedChildrenAttribute)
            }
            current = reference(element, kAXParentAttribute)
        }
        return nil
    }

    private struct SelectedFile {
        let item: AXUIElement
        let owner: (AXUIElement, String)?
    }

    private func selectFile(_ path: URL, in sheet: AXUIElement, window: AXUIElement,
                            fixtureFolderMatches: Bool) throws -> SelectedFile {
        let item: AXUIElement = try until(6, .control) {
            try samePanel(sheet, window: window)
            return try fileItem(path, in: sheet, fixtureFolderMatches: fixtureFolderMatches)
        }
        try samePanel(sheet, window: window)
        try focusedWindow(window)
        try require(recipient(sheet) == .owned && recipient(item) == .owned, .folderRecipient)
        try require(try fileItem(path, in: sheet, fixtureFolderMatches: fixtureFolderMatches)
                    .map { CFEqual($0, item) } == true, .control)
        let selection = SelectedFile(item: item, owner: selectionOwner(item, in: sheet))
        if let (container, attribute) = selection.owner {
            try require(recipient(container) == .owned, .folderRecipient)
            try require(AXUIElementSetAttributeValue(container, attribute as CFString, [item] as CFArray)
                        == .success, .action)
        } else {
            try require(settable(item, kAXSelectedAttribute), .control)
            try require(AXUIElementSetAttributeValue(item, kAXSelectedAttribute as CFString, kCFBooleanTrue)
                        == .success, .action)
        }
        _ = try until(3, .control) {
            try samePanel(sheet, window: window)
            return try selectedFile(selection, path: path, in: sheet, fixtureFolderMatches: fixtureFolderMatches)
                ? true : nil as Bool?
        }
        return selection
    }

    private func selectedFile(_ selected: SelectedFile, path: URL, in sheet: AXUIElement,
                              fixtureFolderMatches: Bool) throws -> Bool {
        let item = selected.item
        guard try fileItem(path, in: sheet, fixtureFolderMatches: fixtureFolderMatches)
            .map({ CFEqual($0, item) }) == true else { return false }
        if let (container, attribute) = selected.owner {
            guard below(container, sheet), let selection = value(container, attribute) as? [AXUIElement] else {
                return false
            }
            return selection.count == 1 && CFEqual(selection[0], item)
        }
        return value(item, kAXSelectedAttribute) as? Bool == true
    }

    private func saveName(_ sheet: AXUIElement, window: AXUIElement) throws -> AXUIElement {
        let labels = ["Save As", "Save As:", "Salva come", "Salva come:", "Salva col nome", "Salva col nome:"]
        return try until(3, .control) {
            try samePanel(sheet, window: window)
            let current = reference(app, kAXFocusedUIElementAttribute)
            observePicker(.fileSelection, current, in: sheet, count: current == nil ? 0 : 1)
            guard let field = current, below(field, sheet), string(field, kAXRoleAttribute) == kAXTextFieldRole,
                  settable(field, kAXValueAttribute) else { return nil }
            let label = reference(field, kAXTitleUIElementAttribute)
            let identified = labels.contains { text in
                string(field, kAXTitleAttribute) == text || string(field, kAXDescriptionAttribute) == text
                    || label.map { below($0, sheet) && matches($0, text) } == true
            }
            return identified ? field : nil
        }
    }

    private func pickerButton(_ sheet: AXUIElement, window: AXUIElement, labels: [String],
                              attribute: String) throws -> AXUIElement {
        return try until(3, .control) {
            try samePanel(sheet, window: window)
            let candidates: [AXUIElement]
            if let declared = reference(sheet, attribute) {
                candidates = [declared]
            } else {
                candidates = try descendants(sheet).filter { button in
                    string(button, kAXRoleAttribute) == kAXButtonRole && below(button, sheet)
                        && labels.contains { matches(button, $0) }
                }
            }
            observePicker(.finalButton, candidates.first, in: sheet, count: candidates.count)
            try require(candidates.count <= 1, .control)
            guard let chosen = candidates.first else { return nil }
            try require(string(chosen, kAXRoleAttribute) == kAXButtonRole && below(chosen, sheet), .control)
            return value(chosen, kAXEnabledAttribute) as? Bool == true ? chosen : nil
        }
    }

    func collisionIdentity(_ sheet: AXUIElement, window: AXUIElement, file: URL) throws -> [UInt64] {
        try samePanel(sheet, window: window)
        let expected = file.standardizedFileURL
        let folder = expected.deletingLastPathComponent()
        let controls = try descendants(sheet)
        let locations = [sheet] + controls.filter { string($0, kAXRoleAttribute) == "AXPathControl" }
        let folders = Set(locations.flatMap {
            [fileURL($0, kAXURLAttribute), fileURL($0, kAXDocumentAttribute)].compactMap { $0 }
        })
        let fileLocations = Set(controls.filter {
            [kAXRowRole, kAXCellRole].contains(string($0, kAXRoleAttribute) ?? "") &&
                matches($0, expected.lastPathComponent)
        }.compactMap { fileURL($0, kAXURLAttribute) })
        try require((folders == [folder] || fileLocations == [expected])
                    && (folders.isEmpty || folders == [folder])
                    && (fileLocations.isEmpty || fileLocations == [expected]), .collisionUnverified)
        let attributes = try FileManager.default.attributesOfItem(atPath: expected.path)
        let sentinel = Data("Rustriva owned replacement sentinel\n".utf8)
        guard attributes[.type] as? FileAttributeType == .typeRegular,
              let device = attributes[.systemNumber] as? NSNumber,
              let inode = attributes[.systemFileNumber] as? NSNumber,
              let size = attributes[.size] as? NSNumber, size.intValue == sentinel.count,
              try Data(contentsOf: expected) == sentinel else {
            throw Stop.collisionUnverified
        }
        return [device.uint64Value, inode.uint64Value]
    }

    func dialog(_ message: String, window: AXUIElement, path: URL?, saving: Bool,
                replacing: Bool = false, changingDirectory: Bool = false, fixtureGate: URL? = nil) throws {
        let sheet = try panel(message, window: window)
        awaitingFixturePanel = false
        var selected: SelectedFile?
        var filename: AXUIElement?
        if let path {
            let directory = path.deletingLastPathComponent()
            let alreadyThere: Bool
            if changingDirectory {
                try require(try visibleFolder(sheet) != directory.path, .fixtureFolder)
                alreadyThere = false
            } else {
                let observed = try visibleFolder(sheet)
                let fixtureMatches = try attestFixtureDirectory(fixtureGate, .initial, in: sheet, window: window)
                let matchingDirectory = observed == directory.path || (observed == nil && fixtureMatches)
                if matchingDirectory || saving {
                    alreadyThere = matchingDirectory
                } else {
                    alreadyThere = try fileItem(path, in: sheet) != nil
                }
            }
            if !alreadyThere { try folder(directory, panel: sheet, window: window) }
            let fixtureMatches = try attestFixtureDirectory(fixtureGate, .selecting, in: sheet, window: window)
            try require(fixtureGate == nil || fixtureMatches, .fixtureFolder)
            if saving {
                let observed = try visibleFolder(sheet)
                try require(observed == directory.path || (observed == nil && fixtureMatches), .control)
                let field = try saveName(sheet, window: window)
                try set(path.lastPathComponent, on: field, in: sheet)
                filename = field
            } else {
                selected = try selectFile(path, in: sheet, window: window, fixtureFolderMatches: fixtureMatches)
            }
        }
        let attribute = path == nil ? kAXCancelButtonAttribute : kAXDefaultButtonAttribute
        let labels = path == nil ? ["Cancel", "Annulla"] : saving ? ["Save", "Salva"] : ["Open", "Apri"]
        let button = try pickerButton(sheet, window: window, labels: labels, attribute: attribute)
        let original: [UInt64]?
        if replacing {
            guard let path else { throw Stop.isolation }
            original = try collisionIdentity(sheet, window: window, file: path)
        } else {
            original = nil
        }
        try samePanel(sheet, window: window)
        // Only the owned AppKit helper supplies this additional path proof. The
        // normal browser never receives a gate or a test path through this channel.
        let fixtureMatches: Bool
        if path != nil {
            fixtureMatches = try attestFixtureDirectory(fixtureGate, .confirming, in: sheet, window: window)
        } else {
            fixtureMatches = false
        }
        try require(path == nil || fixtureGate == nil || fixtureMatches, .fixtureFolder)
        if let path, let selected {
            try require(try selectedFile(selected, path: path, in: sheet, fixtureFolderMatches: fixtureMatches), .control)
        }
        if let path, let filename {
            let observed = try visibleFolder(sheet)
            try require(observed == path.deletingLastPathComponent().path || (observed == nil && fixtureMatches),
                        .control)
            observePicker(.fileSelection, filename, in: sheet, count: 1)
            try require(below(filename, sheet) && string(filename, kAXValueAttribute) == path.lastPathComponent,
                        .control)
        }
        observePicker(.finalButton, button, in: sheet, count: 1)
        try require(CFEqual(try pickerButton(sheet, window: window, labels: labels, attribute: attribute), button),
                    .control)
        let focused = reference(app, kAXFocusedUIElementAttribute)
        observePicker(.finalButton, focused, in: sheet, count: focused == nil ? 0 : 1)
        try require(focused.map { below($0, sheet) } == true, .control)
        observePicker(.finalButton, button, in: sheet, count: 1)
        try click(sheet, button, window)
        if let original, let path {
            let prompt: AXUIElement = try until(6, .sheet) {
                try samePanel(sheet, window: window)
                let prompts = try sheetChildren(sheet)
                guard let prompt = prompts.first else { return nil }
                let names = try descendants(prompt).filter { string($0, kAXRoleAttribute) == kAXStaticTextRole }
                try require(names.contains { node in
                    [kAXTitleAttribute, kAXValueAttribute].contains { attribute in
                        string(node, attribute)?.contains(path.lastPathComponent) == true
                    }
                }, .sheet)
                return prompt
            }
            guard let replace = reference(prompt, kAXDefaultButtonAttribute),
                  matches(replace, "Replace") || matches(replace, "Sostituisci") else { throw Stop.control }
            let current = try collisionIdentity(sheet, window: window, file: path)
            try require(current == original, .collisionUnverified)
            observePicker(.finalButton, replace, in: sheet, count: 1)
            try click(prompt, replace, window)
        }
        observePicker(.panelDismissal, sheet, in: sheet, count: 1)
        _ = try until(6, .sheet) {
            try attachedSheets(window).isEmpty ? true : nil as Bool?
        }
        pickerObservation = nil
    }

    func close(_ window: AXUIElement) throws {
        try require(attachedSheets(window).isEmpty, .sheet)
        guard let close = reference(window, kAXCloseButtonAttribute) else { throw Stop.window }
        try click(window, close, window)
        try finished()
    }

    func closeFixture(_ window: AXUIElement, gate: URL) throws {
        observePicker(.closeWindow, window, in: window, count: 1)
        _ = try until(5, .fixtureCloseHandshake) {
            try focusedWindow(window)
            return try hasPanelGate(gate.appendingPathComponent("panel-responded")) ? true : nil as Bool?
        }
        try require(attachedSheets(window).isEmpty, .sheet)
        let control = reference(window, kAXCloseButtonAttribute)
        observePicker(.closeWindow, control, in: window, count: control == nil ? 0 : 1)
        guard let control, recipient(window) == .owned, recipient(control) == .owned,
              below(control, window), string(control, kAXRoleAttribute) == kAXButtonRole,
              value(control, kAXEnabledAttribute) as? Bool == true else { throw Stop.window }
        try markPanelGate(gate.appendingPathComponent("close-requested"))
        try focusedWindow(window)
        let action = CloseAXResult(AXUIElementPerformAction(control, kAXPressAction as CFString))
        // The returned code remains readable even if AppKit invalidated the AX element.
        pickerObservation = PickerObservation(stage: .closeWindow, role: "button", scope: "owned",
                                              count: 1, ax: action, navigation: nil)
        try require(action == .success, .action)
        _ = try until(5, .fixtureCloseHandshake) {
            // The acknowledged Close can remove the app from foreground. Retained
            // process identity and the delegate's private close marker are still required.
            guard try runningApp() != nil else { throw Stop.launch }
            return try hasPanelGate(gate.appendingPathComponent("window-closed")) ? true : nil as Bool?
        }
        try markPanelGate(gate.appendingPathComponent("finish"))
        try finished()
        pickerObservation = nil
    }

    func finished() throws {
        _ = try until(6, .timeout) { process.isRunning ? nil as Bool? : true }
        guard process.terminationReason == .exit && process.terminationStatus == 0 else {
            throw exitFailure()
        }
    }
}

private func controlled(_ executable: URL, _ args: [String], home: String?, stagePipe: Pipe? = nil,
                        panelGate: URL? = nil,
                        _ work: (UI, AXUIElement) throws -> Void) throws {
    try beforeInput()
    let file = try FileHandle(forReadingFrom: executable)
    defer { try? file.close() }
    let image = try FileIdentity.held(file)
    try require(try FileIdentity.at(executable) == image, .nativeExecutableMismatch)
    let child = Process()
    child.executableURL = executable
    child.arguments = args
    if let home {
        // The separate Aqua machine/account is the WebKit store isolation boundary.
        // HOME directs ordinary Rustriva profile paths into the owned fixture only.
        child.environment = ["HOME": home, "PATH": "/usr/bin:/bin", "TMPDIR": home]
    }
    if let stagePipe { child.standardOutput = stagePipe }
    else { child.standardOutput = FileHandle.nullDevice }
    child.standardError = FileHandle.nullDevice
    child.standardInput = FileHandle.nullDevice
    do { try child.run() } catch { throw Stop.launch }
    try? stagePipe?.fileHandleForWriting.close()
    defer {
        if child.isRunning {
            child.terminate()
            // Stop the owned PID only. The caller treats this as a failed case.
            if (try? until(2, .cleanup, { child.isRunning ? nil as Bool? : true })) == nil {
                kill(child.processIdentifier, SIGKILL)
            }
            child.waitUntilExit()
        }
    }
    let ui = UI(process: child, executable: executable, file: file, image: image, fixture: stagePipe != nil)
    _ = try ui.readyApp()
    try require(AXUIElementSetMessagingTimeout(ui.app, 1) == .success, .action)
    let window = try ui.readyWindow()
    try beforeInput()
    // Give only the freshly launched, attributed app its initial activation.
    // After that point any foreground loss vetoes input rather than restoring it.
    if try !ui.frontmost() {
        guard let running = try ui.runningApp() else { throw Stop.launch }
        try require(running.activate(options: []), .initialActivation)
    }
    _ = try until(5, .initialForeground) {
        try ui.frontmost() ? true : nil as Bool?
    }
    if let panelGate {
        try ui.authorizeFixturePanel(panelGate, window: window)
    } else {
        try ui.focusedWindow(window)
    }
    do {
        try work(ui, window)
    } catch let reason as Stop {
        guard let observation = ui.pickerObservation else { throw reason }
        throw PickerFailure(reason: reason, observation: observation)
    }
    try require(!child.isRunning, .cleanup)
}

private let controlMessage = "Rustriva native picker control"

private final class FixtureWindow: NSObject, NSWindowDelegate {
    var status = FixtureExit.result.rawValue
    var windowKey = false
    var panelAttached = false
    var windowClosed = false

    func windowWillClose(_ notification: Notification) { windowClosed = true }
}

private func observeFixture(_ deadline: TimeInterval, _ error: FixtureExit,
                            _ observe: @escaping () -> Bool, _ ready: @escaping () -> Void) {
    if observe() {
        ready()
    } else if ProcessInfo.processInfo.systemUptime >= deadline {
        exit(error.rawValue)
    } else {
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(50)) {
            observeFixture(deadline, error, observe, ready)
        }
    }
}

private func helper(_ mode: String, expecting: URL?, folder: URL, gate: URL) throws {
    FixtureStage.started.report()
    let app = NSApplication.shared
    if app.activationPolicy() != .regular {
        try require(app.setActivationPolicy(.regular), .initialActivation)
    }
    app.finishLaunching()
    let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 240),
                          styleMask: [.titled, .closable], backing: .buffered, defer: false)
    window.isReleasedWhenClosed = false
    window.title = controlMessage
    window.center()
    let owner = FixtureWindow()
    window.delegate = owner
    let panel: NSSavePanel = mode == "save" ? NSSavePanel() : NSOpenPanel()
    panel.message = controlMessage
    panel.directoryURL = folder
    if mode == "save" { panel.nameFieldStringValue = "initial.txt" }
    func frontmost() -> Bool {
        app.isActive && NSWorkspace.shared.frontmostApplication?.processIdentifier == getpid()
    }
    func keyWindow() -> Bool {
        window.isVisible && !window.isMiniaturized && window.isKeyWindow && app.keyWindow === window
    }
    var answered: Set<DirectoryCheckpoint> = []
    func observeDirectoryRequests() {
        guard let expecting, panel.isVisible, window.attachedSheet === panel, !owner.windowClosed,
              frontmost() else { return }
        do {
            for checkpoint in DirectoryCheckpoint.allCases where !answered.contains(checkpoint) {
                guard try hasPanelGate(checkpoint.file(gate, result: "request")) else { continue }
                let current = panel.directoryURL?.resolvingSymlinksInPath().standardizedFileURL.path
                let target = expecting.deletingLastPathComponent().standardizedFileURL.path
                try markPanelGate(checkpoint.file(gate, result: current == target ? "match" : "different"))
                answered.insert(checkpoint)
            }
        } catch { exit(FixtureExit.initialFolder.rawValue) }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(50)) {
            observeDirectoryRequests()
        }
    }
    var acknowledged = false
    func markClose(_ name: String, stage: FixtureStage) {
        do { try markPanelGate(gate.appendingPathComponent(name)) }
        catch { exit(FixtureExit.closeHandshake.rawValue) }
        stage.report()
    }
    func awaitClose() {
        observeFixture(ProcessInfo.processInfo.systemUptime + 6, .closeHandshake, { owner.windowClosed }) {
            guard (try? hasPanelGate(gate.appendingPathComponent("close-requested"))) == true else {
                exit(FixtureExit.closeHandshake.rawValue)
            }
            markClose("window-closed", stage: .windowClosed)
            observeFixture(ProcessInfo.processInfo.systemUptime + 5, .closeHandshake, {
                (try? hasPanelGate(gate.appendingPathComponent("finish"))) == true
            }) {
                guard let wake = NSEvent.otherEvent(with: .applicationDefined, location: .zero,
                                                    modifierFlags: [], timestamp: 0, windowNumber: 0,
                                                    context: nil, subtype: 0, data1: 0, data2: 0) else {
                    exit(FixtureExit.closeHandshake.rawValue)
                }
                acknowledged = true
                app.stop(nil)
                app.postEvent(wake, atStart: false)
            }
        }
    }
    func openPanel() {
        do { try aqua() } catch { exit(FixtureExit.aqua.rawValue) }
        guard frontmost() else { exit(FixtureExit.openingForeground.rawValue) }
        guard keyWindow() else { exit(FixtureExit.keyWindow.rawValue) }
        guard window.attachedSheet == nil && !panel.isVisible else { exit(FixtureExit.sheet.rawValue) }
        FixtureStage.panelRequested.report()
        panel.beginSheetModal(for: window) { answer in
            if let expecting {
                if answer == .OK {
                    owner.status = panel.url?.standardizedFileURL == expecting.standardizedFileURL
                        ? 0 : FixtureExit.wrongFile.rawValue
                } else if answer == .cancel {
                    owner.status = FixtureExit.unexpectedCancel.rawValue
                }
            } else if answer == .cancel {
                owner.status = 0
            } else if answer == .OK {
                owner.status = FixtureExit.unexpectedAccept.rawValue
            }
            guard owner.panelAttached && !owner.windowClosed else { exit(FixtureExit.closeHandshake.rawValue) }
            markClose("panel-responded", stage: .panelResponded)
            awaitClose()
        }
        observeFixture(ProcessInfo.processInfo.systemUptime + 3, .sheet, {
            guard frontmost() else { exit(FixtureExit.openingForeground.rawValue) }
            return window.attachedSheet === panel && panel.sheetParent === window && panel.isVisible
        }) {
            guard panel.directoryURL?.resolvingSymlinksInPath().standardizedFileURL.path
                    == folder.standardizedFileURL.path else {
                exit(FixtureExit.initialFolder.rawValue)
            }
            do { try markPanelGate(gate.appendingPathComponent("attached")) }
            catch { exit(FixtureExit.authorization.rawValue) }
            owner.panelAttached = true
            FixtureStage.panelVisible.report()
            observeDirectoryRequests()
        }
    }
    func waitForController() {
        observeFixture(ProcessInfo.processInfo.systemUptime + 5, .authorization, {
            guard frontmost() else { exit(FixtureExit.openingForeground.rawValue) }
            guard keyWindow() else { exit(FixtureExit.keyWindow.rawValue) }
            do { return try hasPanelGate(gate) }
            catch { exit(FixtureExit.authorization.rawValue) }
        }, openPanel)
    }
    DispatchQueue.main.async {
        window.orderFront(nil)
        observeFixture(ProcessInfo.processInfo.systemUptime + 3, .window,
                       { window.isVisible && !window.isMiniaturized }) {
            do { try aqua() } catch { exit(FixtureExit.aqua.rawValue) }
            FixtureStage.windowReady.report()
            observeFixture(ProcessInfo.processInfo.systemUptime + 12, .foreground, frontmost) {
                _ = NotificationCenter.default.addObserver(forName: NSApplication.didResignActiveNotification,
                                                           object: app, queue: .main) { _ in
                    if owner.windowClosed { return }
                    let reason: FixtureExit = owner.windowKey && !owner.panelAttached
                        ? .openingForeground : .lostForeground
                    exit(reason.rawValue)
                }
                window.makeKey()
                observeFixture(ProcessInfo.processInfo.systemUptime + 3, .keyWindow, {
                    guard frontmost() else { exit(FixtureExit.lostForeground.rawValue) }
                    return keyWindow()
                }) {
                    owner.windowKey = true
                    FixtureStage.keyWindowReady.report()
                    waitForController()
                }
            }
        }
    }
    withExtendedLifetime((window, panel, owner)) { app.run() }
    guard acknowledged && owner.windowClosed else { throw Stop.fixtureCloseHandshake }
    exit(owner.status)
}

private func positiveControl(_ fixture: URL, workspace: URL, suite: String) throws {
    let input = workspace.appendingPathComponent("control-input.txt")
    let output = workspace.appendingPathComponent("control-output.txt")
    let otherFolder = workspace.appendingPathComponent("moved")
    let otherInput = otherFolder.appendingPathComponent("control-input.txt")
    let otherOutput = otherFolder.appendingPathComponent("control-output.txt")
    let cases: [(String, URL?, Bool)] = [
        ("open", nil, false), ("save", nil, false),
        ("open", input, false), ("save", output, false),
        ("open", otherInput, true), ("save", otherOutput, true),
    ]
    for (index, test) in cases.enumerated() {
        let (mode, file, moving) = test
        if (file == nil) != (suite == "cancel") { continue }
        let selection = moving ? "move" : file == nil ? "cancel" : "accept"
        let gate = workspace.deletingLastPathComponent().appendingPathComponent("panel-permit-\(index)")
        try require(!FileManager.default.fileExists(atPath: gate.path), .isolation)
        let args = ["helper", mode, workspace.path, file?.path ?? "-", gate.path]
        let stagePipe = Pipe()
        do {
            try controlled(fixture, args, home: nil, stagePipe: stagePipe, panelGate: gate) { ui, window in
                try ui.dialog(controlMessage, window: window, path: file, saving: mode == "save",
                              changingDirectory: moving, fixtureGate: gate)
                try ui.closeFixture(window, gate: gate)
            }
        } catch let reason as Stop {
            throw AppKitFailure(panel: mode, selection: selection, reason: reason,
                                stage: FixtureStage.last(stagePipe), picker: nil)
        } catch let failure as PickerFailure {
            throw AppKitFailure(panel: mode, selection: selection, reason: failure.reason,
                                stage: FixtureStage.last(stagePipe), picker: failure.observation)
        }
        print("appkit-\(mode)-\(selection)-complete")
    }
}

private func regular(_ executable: URL, home: URL, file: URL?, locale: String, route: String,
                     mode: String, url: String) throws {
    let italian = locale == "it"
    func copy(_ en: String, _ it: String) -> String { italian ? it : en }
    var args = ["--profile", "1"]
    if route == "save" {
        try require(url.hasPrefix("http://127.0.0.1:"), .isolation)
        args += ["--open", url]
    }
    try controlled(executable, args, home: home.path) { ui, window in
        let desired = copy("Switch to Italian", "Passa all’inglese")
        let other = copy("Passa all’inglese", "Switch to Italian")
        let language = try until(5, .control) {
            try ui.foreground()
            let hits = try descendants(window).filter {
                string($0, kAXRoleAttribute) == kAXButtonRole && (matches($0, desired) || matches($0, other))
            }
            try require(hits.count <= 1, .control)
            return hits.first
        }
        if matches(language, other) { try ui.click(window, language, window) }
        _ = try ui.named(desired, role: kAXButtonRole, in: window)

        if route == "setup" {
            try ui.button(copy("Choose settings", "Scegli le impostazioni"), window: window)
        } else {
            try ui.button(copy("Browser options", "Opzioni del browser"), window: window)
            try ui.button(copy("Settings", "Impostazioni"), window: window)
        }

        if mode == "undo" {
            try ui.button(copy("Import history", "Cronologia importazioni"), window: window)
            try ui.button(copy("Undo… · Import 2", "Annulla… · Importazione 2"), window: window)
            _ = try ui.named(copy("Undo import 2?", "Annullare l’importazione 2?"),
                             role: "AXHeading", in: window)
            try ui.button(copy("Undo import", "Annulla importazione"), window: window)
            _ = try ui.named(copy("Import 2 undone", "Importazione 2 annullata"),
                             role: "AXHeading", in: window)
        } else if route == "save" {
            try ui.button(copy("Save text…", "Salva testo…"), window: window)
            try ui.dialog(copy("Save an anonymous text copy", "Salva una copia anonima del testo"),
                          window: window, path: file, saving: true, replacing: mode == "collision")
            let status = mode == "cancel" ? copy("Save cancelled.", "Salvataggio annullato.")
                : mode == "collision" ? copy("A file with that name already exists.", "Esiste già un file con questo nome.")
                : copy("Text saved.", "Testo salvato.")
            _ = try ui.named(status, role: kAXStaticTextRole, in: window)
        } else {
            try ui.button(copy("Import files…", "Importa file…"), window: window)
            try ui.dialog(copy("Preview Edge favorites or a Rustriva session",
                               "Anteprima dei preferiti di Edge o di una sessione Rustriva"),
                          window: window, path: file, saving: false)
            if mode == "cancel" {
                try ui.focus(copy("Browser options", "Opzioni del browser"), window: window)
            } else {
                _ = try ui.named(copy("Import preview", "Anteprima importazione"), role: "AXHeading", in: window)
                if mode == "preview-cancel" {
                    try ui.button(copy("Cancel", "Annulla"), window: window)
                    try ui.focus(copy("Browser options", "Opzioni del browser"), window: window)
                } else {
                    try ui.button(copy("Import to collection", "Importa nella raccolta"), window: window)
                    let done = mode == "append" ? copy("Import 2 complete", "Importazione 2 completata")
                        : copy("Import 1 complete", "Importazione 1 completata")
                    _ = try ui.named(done,
                                     role: "AXHeading", in: window)
                }
            }
        }
        try ui.close(window)
    }
}

private func run() throws {
    let args = Array(CommandLine.arguments.dropFirst())
    func url(_ value: String) -> URL { URL(fileURLWithPath: value).resolvingSymlinksInPath() }
    switch args.first {
    case "preflight" where args.count == 1:
        try beforeInput()
        print("ready")
    case "helper" where args.count == 5 && ["open", "save"].contains(args[1]):
        try helper(args[1], expecting: args[3] == "-" ? nil : url(args[3]),
                   folder: url(args[2]), gate: url(args[4]))
    case "control" where args.count == 4 && ["cancel", "select"].contains(args[3]):
        try positiveControl(url(args[1]), workspace: url(args[2]), suite: args[3])
        print("appkit-control-complete")
    case "regular" where args.count == 8 && ["en", "it"].contains(args[4])
        && ["setup", "settings", "save"].contains(args[5])
        && ["cancel", "preview-cancel", "accept", "collision", "append", "undo"].contains(args[6]):
        try regular(url(args[1]), home: url(args[2]), file: args[3] == "-" ? nil : url(args[3]),
                    locale: args[4], route: args[5], mode: args[6], url: args[7])
        print("regular-ui-complete")
    default:
        throw Stop.isolation
    }
}

do {
    try run()
} catch let failure as AppKitFailure {
    print("appkit-\(failure.panel)-\(failure.selection)-\(failure.reason.rawValue)")
    if let stage = failure.stage { print("fixture-stage=\(stage.rawValue)") }
    if let picker = failure.picker { print(picker.status) }
    exit(1)
} catch let failure as PickerFailure {
    print(failure.reason.rawValue)
    print(failure.observation.status)
    exit(1)
} catch let failure as Stop {
    if CommandLine.arguments.dropFirst().first == "helper" {
        exit(FixtureExit(failure).rawValue)
    }
    print(failure.rawValue)
    exit([Stop.aquaUnavailable, .accessibilityUnavailable, .targetedInputUnavailable].contains(failure) ? 77 : 1)
} catch {
    print(Stop.result.rawValue)
    exit(1)
}
