import AppKit
import CoreGraphics

// Inspect only the PID of the owned child and send a normal AppKit quit request.
guard CommandLine.arguments.count == 2, let pid = Int32(CommandLine.arguments[1]), pid > 1 else {
    exit(2)
}

for _ in 0..<120 {
    guard let app = NSRunningApplication(processIdentifier: pid), !app.isTerminated else {
        Thread.sleep(forTimeInterval: 0.1)
        continue
    }
    let rows = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements],
                                         kCGNullWindowID) as? [[String: Any]] ?? []
    let windows = rows.filter {
        ($0[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid
            && ($0[kCGWindowLayer as String] as? NSNumber)?.intValue == 0
    }
    if windows.count == 2 {
        exit(app.terminate() ? 0 : 1)
    }
    Thread.sleep(forTimeInterval: 0.1)
}
exit(1)
