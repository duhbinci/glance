// Menu bar app for the Mac. It runs the bundled `glance-helper` program, which serves the phones,
// asks it for its state through the same local socket as the program's own commands, and opens the
// window (`glance-window`), which is a program of its own.

import AppKit
import ServiceManagement

/// The part of the helper's `status` answer that the menu shows.
struct Reply: Decodable {
    let ok: Bool
    var connectedPhones: Int?
}

/// A connection to the helper's socket: one request, then one line back.
final class Control: @unchecked Sendable {
    private let file: Int32
    private var buffer = Data()

    static let folder = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Application Support/Glance Helper", isDirectory: true)

    init?(_ request: [String: Any]) {
        file = socket(AF_UNIX, SOCK_STREAM, 0)
        guard file >= 0 else { return nil }
        var noSignal: Int32 = 1
        setsockopt(file, SOL_SOCKET, SO_NOSIGPIPE, &noSignal, socklen_t(MemoryLayout<Int32>.size))
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let path = Array(Self.folder.appendingPathComponent("data/control.sock").path.utf8)
        guard path.count < MemoryLayout.size(ofValue: address.sun_path),
            var line = try? JSONSerialization.data(withJSONObject: request)
        else { return nil }
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: path) }
        let connected = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                connect(file, $0, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        line.append(0x0A)
        let sent = line.withUnsafeBytes { write(file, $0.baseAddress, $0.count) }
        guard connected == 0, sent == line.count else { return nil }
    }

    deinit { close(file) }

    /// Waits for the next answer.
    func next() -> Reply? {
        while true {
            if let end = buffer.firstIndex(of: 0x0A) {
                let line = Data(buffer[buffer.startIndex..<end])
                buffer.removeSubrange(buffer.startIndex...end)
                return try? JSONDecoder().decode(Reply.self, from: line)
            }
            var chunk = [UInt8](repeating: 0, count: 4096)
            let count = read(file, &chunk, chunk.count)
            guard count > 0, buffer.count < 1 << 20 else { return nil }
            buffer.append(contentsOf: chunk[0..<count])
        }
    }

    /// Sends a request and gives its first answer on the main thread.
    static func ask(_ request: [String: Any], then done: @escaping @MainActor (Reply?) -> Void) {
        nonisolated(unsafe) let request = request
        DispatchQueue.global(qos: .userInitiated).async {
            let reply = Control(request)?.next()
            DispatchQueue.main.async { done(reply) }
        }
    }
}

/// Runs the helper program and starts it again when it ends by itself.
@MainActor
final class Helper {
    private var process: Process?
    private var stopping = false
    private var wait: TimeInterval = 2

    static let log = FileManager.default.homeDirectoryForCurrentUser
        .appendingPathComponent("Library/Logs/Glance Helper.log")

    func start() {
        guard !stopping, let program = Bundle.main.url(forAuxiliaryExecutable: "glance-helper") else { return }
        let process = Process()
        process.executableURL = program
        process.arguments = ["run"]
        // Each start begins a new log, so it cannot grow without end.
        FileManager.default.createFile(atPath: Self.log.path, contents: nil)
        if let log = try? FileHandle(forWritingTo: Self.log) {
            process.standardOutput = log
            process.standardError = log
        }
        let started = Date()
        process.terminationHandler = { _ in
            DispatchQueue.main.async { [weak self] in self?.ended(after: Date().timeIntervalSince(started)) }
        }
        do {
            try process.run()
            self.process = process
        } catch {
            ended(after: 0)
        }
    }

    private func ended(after seconds: TimeInterval) {
        process = nil
        guard !stopping else { return }
        wait = seconds > 60 ? 2 : min(wait * 2, 60)
        DispatchQueue.main.asyncAfter(deadline: .now() + wait) { [weak self] in
            guard let self, self.process == nil else { return }
            self.start()
        }
    }

    /// Ends the running program; it comes back with the new settings.
    func restart() {
        wait = 1
        if let process { process.terminate() } else { start() }
    }

    func stop() {
        stopping = true
        process?.terminate()
        process?.waitUntilExit()
    }
}

/// The helper's window. It runs as its own program, so it is only there while it is open.
@MainActor
final class Window {
    private var process: Process?

    func open(_ page: String? = nil) {
        if let process, process.isRunning {
            NSRunningApplication(processIdentifier: process.processIdentifier)?.activate(options: .activateAllWindows)
            return
        }
        guard let program = Bundle.main.url(forAuxiliaryExecutable: "glance-window") else { return }
        let process = Process()
        process.executableURL = program
        process.arguments = page.map { ["--page", $0] } ?? []
        do {
            try process.run()
            self.process = process
        } catch {
            NSApp.activate(ignoringOtherApps: true)
            NSAlert(error: error).runModal()
        }
    }

    func close() { process?.terminate() }
}

@MainActor
final class App: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let helper = Helper()
    private let window = Window()
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let status = NSMenuItem(title: "Starting…", action: nil, keyEquivalent: "")
    private let login = NSMenuItem(title: "Start at login", action: #selector(toggleLogin), keyEquivalent: "")

    func applicationDidFinishLaunching(_ notification: Notification) {
        let image = NSImage(systemSymbolName: "rectangle.on.rectangle", accessibilityDescription: "Glance Helper")
        image?.isTemplate = true
        item.button?.image = image
        let menu = NSMenu()
        menu.delegate = self
        for entry in [
            status, .separator(),
            NSMenuItem(title: "Open Glance Helper", action: #selector(show), keyEquivalent: "o"),
            NSMenuItem(title: "Pair a phone…", action: #selector(pair), keyEquivalent: ""),
            NSMenuItem(title: "Settings…", action: #selector(settings), keyEquivalent: ","), .separator(),
            NSMenuItem(title: "Restart helper", action: #selector(restart), keyEquivalent: ""),
            login, .separator(),
            NSMenuItem(title: "Quit Glance Helper", action: #selector(quit), keyEquivalent: "q"),
        ] {
            if entry.action != nil { entry.target = self }
            menu.addItem(entry)
        }
        item.menu = menu
        let first = !FileManager.default.fileExists(
            atPath: Control.folder.appendingPathComponent("config.toml").path)
        helper.start()
        // The first start shows the window; later ones, at login too, stay in the menu bar.
        if first { window.open() }
    }

    /// Opened again from Finder or Spotlight.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        window.open()
        return false
    }

    func applicationWillTerminate(_ notification: Notification) {
        window.close()
        helper.stop()
    }

    func menuWillOpen(_ menu: NSMenu) {
        login.state = SMAppService.mainApp.status == .enabled ? .on : .off
        Control.ask(["cmd": "status"]) { [status] reply in
            status.title = switch reply?.connectedPhones {
            case nil: "Helper is not running"
            case 0: "No phone connected"
            case 1: "1 phone connected"
            case let count?: "\(count) phones connected"
            }
        }
    }

    @objc private func show() { window.open() }

    @objc private func pair() { window.open("pair") }

    @objc private func settings() { window.open("settings") }

    @objc private func restart() { helper.restart() }

    @objc private func toggleLogin() {
        do {
            if SMAppService.mainApp.status == .enabled {
                try SMAppService.mainApp.unregister()
            } else {
                try SMAppService.mainApp.register()
            }
        } catch {
            NSApp.activate(ignoringOtherApps: true)
            NSAlert(error: error).runModal()
        }
    }

    @objc private func quit() { NSApp.terminate(nil) }
}

@main
enum Main {
    @MainActor static func main() {
        let app = NSApplication.shared
        let delegate = App()
        app.delegate = delegate
        app.setActivationPolicy(.accessory)
        withExtendedLifetime(delegate) { app.run() }
    }
}
