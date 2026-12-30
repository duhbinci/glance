// Menu bar app for the Mac. It runs the bundled `glance-helper` program, which serves the phones,
// and talks to it through the same local socket as the program's own commands.

import AppKit
import CoreImage.CIFilterBuiltins
import ServiceManagement

/// One paired phone, as `{"cmd": "devices"}` lists it.
struct Phone: Decodable {
    let id: String
    let name: String
}

/// Any answer of the helper; each command fills its own fields.
struct Reply: Decodable {
    let ok: Bool
    var error: String?
    var uri: String?
    var status: String?
    var name: String?
    var connectedPhones: Int?
    var devices: [Phone]?
}

/// A connection to the helper's socket: one request, then one or more lines back.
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

    /// Ends a waiting `next()`; the helper then takes back an open pairing code.
    func cancel() { shutdown(file, SHUT_RDWR) }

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

/// Shows a pairing code until a phone used it or the window closes.
@MainActor
final class PairWindow: NSObject, NSWindowDelegate {
    private var window: NSWindow?
    private var control: Control?

    func open() {
        window?.close()
        let picture = NSImageView()
        picture.imageScaling = .scaleNone
        let text = NSTextField(wrappingLabelWithString: "Making a code…")
        text.alignment = .center
        text.isSelectable = true
        let stack = NSStackView(views: [picture, text])
        stack.orientation = .vertical
        stack.spacing = 16
        stack.edgeInsets = NSEdgeInsets(top: 24, left: 24, bottom: 24, right: 24)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 380, height: 460),
            styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "Pair a phone"
        window.isReleasedWhenClosed = false
        window.contentView = stack
        window.delegate = self
        text.widthAnchor.constraint(equalToConstant: 332).isActive = true
        window.center()
        self.window = window
        NSApp.activate(ignoringOtherApps: true)
        window.makeKeyAndOrderFront(nil)

        // The phone may see figures and control music; it has no other rights.
        let request: [String: Any] = [
            "cmd": "pair", "permissions": ["view": true, "media": true, "actions": false],
        ]
        nonisolated(unsafe) let message = request
        DispatchQueue.global(qos: .userInitiated).async {
            let control = Control(message)
            let first = control?.next()
            DispatchQueue.main.async {
                guard self.window === window, let control, let uri = first?.uri else {
                    control?.cancel()
                    text.stringValue = first?.error ?? "The helper is not running. Try again in a moment."
                    return
                }
                self.control = control
                picture.image = Self.code(uri)
                text.stringValue = Self.words(uri)
                window.setContentSize(stack.fittingSize)
                DispatchQueue.global(qos: .userInitiated).async {
                    let last = control.next()
                    DispatchQueue.main.async {
                        guard self.window === window, self.control === control else { return }
                        picture.image = nil
                        text.stringValue = switch last?.status {
                        case "paired": "\(last?.name ?? "The phone") is paired."
                        case "expired": "The code ran out. Open this window again for a new one."
                        default: "Pairing ended."
                        }
                    }
                }
            }
        }
    }

    func windowWillClose(_ notification: Notification) {
        control?.cancel()
        control = nil
        window = nil
    }

    private static func code(_ uri: String) -> NSImage? {
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(uri.utf8)
        filter.correctionLevel = "L"
        guard let small = filter.outputImage else { return nil }
        // Whole points per module keep the edges sharp; four modules stay white around the code.
        let scale = max(3, (300 / small.extent.width).rounded(.down))
        let image = small.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        let edge = image.extent.width + scale * 8
        let white = CIImage(color: .white).cropped(to: CGRect(x: 0, y: 0, width: edge, height: edge))
        let placed = image.transformed(
            by: CGAffineTransform(
                translationX: scale * 4 - image.extent.minX, y: scale * 4 - image.extent.minY))
        let picture = NSImage(size: NSSize(width: edge, height: edge))
        picture.addRepresentation(NSCIImageRep(ciImage: placed.composited(over: white)))
        return picture
    }

    /// The address and code in words, for a phone that cannot scan.
    private static func words(_ uri: String) -> String {
        let items = URLComponents(string: uri)?.queryItems ?? []
        let hint = "On the phone, open Settings, then the pairing screen, and scan this code."
        guard let code = items.first(where: { $0.name == "c" })?.value,
            let address = items.first(where: { $0.name == "a" })?.value
        else { return hint }
        return "\(hint)\n\nOr type the address \(address) and the code \(code)."
    }
}

@MainActor
final class App: NSObject, NSApplicationDelegate, NSMenuDelegate {
    private let helper = Helper()
    private let pairing = PairWindow()
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
    private let status = NSMenuItem(title: "Starting…", action: nil, keyEquivalent: "")
    private let phones = NSMenuItem(title: "Paired phones", action: nil, keyEquivalent: "")
    private let login = NSMenuItem(title: "Start at login", action: #selector(toggleLogin), keyEquivalent: "")

    func applicationDidFinishLaunching(_ notification: Notification) {
        let image = NSImage(systemSymbolName: "rectangle.on.rectangle", accessibilityDescription: "Glance Helper")
        image?.isTemplate = true
        item.button?.image = image
        let menu = NSMenu()
        menu.delegate = self
        phones.submenu = NSMenu()
        for entry in [
            status, .separator(),
            NSMenuItem(title: "Pair a phone…", action: #selector(pair), keyEquivalent: ""),
            phones, .separator(),
            NSMenuItem(title: "Edit settings…", action: #selector(settings), keyEquivalent: ""),
            NSMenuItem(title: "Restart helper", action: #selector(restart), keyEquivalent: ""),
            NSMenuItem(title: "Show log", action: #selector(log), keyEquivalent: ""),
            login, .separator(),
            NSMenuItem(title: "Quit Glance Helper", action: #selector(quit), keyEquivalent: "q"),
        ] {
            if entry.action != nil { entry.target = self }
            menu.addItem(entry)
        }
        item.menu = menu
        helper.start()
    }

    func applicationWillTerminate(_ notification: Notification) { helper.stop() }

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
        Control.ask(["cmd": "devices"]) { [weak self] reply in self?.list(reply?.devices ?? []) }
    }

    private func list(_ devices: [Phone]) {
        let menu = NSMenu()
        for phone in devices {
            let entry = NSMenuItem(title: "Remove \(phone.name)…", action: #selector(remove), keyEquivalent: "")
            entry.target = self
            entry.representedObject = phone
            menu.addItem(entry)
        }
        if devices.isEmpty { menu.addItem(NSMenuItem(title: "None yet", action: nil, keyEquivalent: "")) }
        phones.submenu = menu
    }

    @objc private func pair() { pairing.open() }

    @objc private func remove(_ sender: NSMenuItem) {
        guard let phone = sender.representedObject as? Phone else { return }
        let alert = NSAlert()
        alert.messageText = "Remove \(phone.name)?"
        alert.informativeText = "It can no longer connect until you pair it again."
        alert.addButton(withTitle: "Remove")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        if alert.runModal() == .alertFirstButtonReturn {
            Control.ask(["cmd": "revoke", "id": phone.id]) { _ in }
        }
    }

    @objc private func settings() {
        let file = Control.folder.appendingPathComponent("config.toml")
        let editor = URL(fileURLWithPath: "/System/Applications/TextEdit.app")
        NSWorkspace.shared.open([file], withApplicationAt: editor, configuration: .init())
    }

    @objc private func restart() { helper.restart() }

    @objc private func log() { NSWorkspace.shared.open(Helper.log) }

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
