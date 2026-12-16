import AppKit
import CryptoKit
import Foundation
import Virtualization

// Try Obuntu — Native Apple Silicon VM Runner (Swift + Apple Virtualization.framework)
// Runs Obuntu 26.04.1 LTS (arm64) at native Apple Silicon speed with Retina VirtIO GPU,
// audio, clipboard sharing, shared folder (~/ObuntuShared), and full Super/Command key capture.

final class ObuntuDownloader: NSObject, URLSessionDownloadDelegate {
    var onProgress: ((Double, String) -> Void)?
    var onFinish: ((Result<URL, Error>) -> Void)?
    private var destURL: URL!
    private lazy var session = URLSession(configuration: .default, delegate: self, delegateQueue: .main)

    func download(from url: URL, to dest: URL) {
        self.destURL = dest
        session.downloadTask(with: url).resume()
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask,
                    didWriteData bytesWritten: Int64, totalBytesWritten: Int64,
                    totalBytesExpectedToWrite: Int64) {
        let mb = Double(totalBytesWritten) / (1024 * 1024)
        if totalBytesExpectedToWrite > 0 {
            let totalMb = Double(totalBytesExpectedToWrite) / (1024 * 1024)
            let frac = Double(totalBytesWritten) / Double(totalBytesExpectedToWrite)
            onProgress?(frac, String(format: "Downloading Obuntu arm64 ISO… %.0f / %.0f MB", mb, totalMb))
        } else {
            onProgress?(0.0, String(format: "Downloading Obuntu arm64 ISO… %.0f MB", mb))
        }
    }

    func urlSession(_ session: URLSession, downloadTask: URLSessionDownloadTask,
                    didFinishDownloadingTo location: URL) {
        do {
            let fm = FileManager.default
            try fm.createDirectory(at: destURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            if fm.fileExists(atPath: destURL.path) { try fm.removeItem(at: destURL) }
            try fm.moveItem(at: location, to: destURL)
            onFinish?(.success(destURL))
        } catch {
            onFinish?(.failure(error))
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        if let error = error { onFinish?(.failure(error)) }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate, VZVirtualMachineDelegate {
    private let isoURL = URL(string: "https://assets.obuntu.dev/iso/latest/obuntu-26.04.1-arm64.iso")!
    private let sumsURL = URL(string: "https://assets.obuntu.dev/iso/latest/SHA256SUMS")!

    private var window: NSWindow!
    private var vmView: VZVirtualMachineView!
    private var setupOverlay: NSView!
    private var statusLabel: NSTextField!
    private var detailLabel: NSTextField!
    private var progressBar: NSProgressIndicator!
    private var startButton: NSButton!
    private var resetButton: NSButton!

    private var vm: VZVirtualMachine?
    private let downloader = ObuntuDownloader()

    private var appSupportDir: URL {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first!
        return base.appendingPathComponent("ObuntuVM", isDirectory: true)
    }
    private var localISO: URL { appSupportDir.appendingPathComponent("obuntu-26.04.1-arm64.iso") }
    private var diskImage: URL { appSupportDir.appendingPathComponent("obuntu-disk.img") }
    private var nvramFile: URL { appSupportDir.appendingPathComponent("nvram.bin") }
    private var machineIdFile: URL { appSupportDir.appendingPathComponent("machine-id.bin") }
    private var sharedFolder: URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("ObuntuShared", isDirectory: true)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        buildMenu()
        buildUI()
        refreshReadyState()
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }

    private func buildMenu() {
        let mainMenu = NSMenu()
        let appItem = NSMenuItem()
        mainMenu.addItem(appItem)
        let appMenu = NSMenu()
        appMenu.addItem(withTitle: "Reset Obuntu VM Disk…", action: #selector(resetVMClicked), keyEquivalent: "")
        appMenu.addItem(withTitle: "Open Shared Folder (~/ObuntuShared)", action: #selector(openSharedFolder), keyEquivalent: "o")
        appMenu.addItem(NSMenuItem.separator())
        appMenu.addItem(withTitle: "Quit Try Obuntu", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        NSApp.mainMenu = mainMenu
    }

    private func buildUI() {
        let bg = NSColor(calibratedRed: 0.043, green: 0.055, blue: 0.071, alpha: 1.0)
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1280, height: 800),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered, defer: false
        )
        window.title = "Try Obuntu — Ubuntu 26.04.1 LTS (Apple Silicon Native)"
        window.backgroundColor = bg
        window.center()

        let root = NSView(frame: window.contentView!.bounds)
        root.autoresizingMask = [.width, .height]
        window.contentView = root

        vmView = VZVirtualMachineView(frame: root.bounds)
        vmView.autoresizingMask = [.width, .height]
        vmView.capturesSystemKeys = true
        vmView.isHidden = true
        root.addSubview(vmView)

        setupOverlay = NSView(frame: root.bounds)
        setupOverlay.autoresizingMask = [.width, .height]
        setupOverlay.wantsLayer = true
        setupOverlay.layer?.backgroundColor = bg.cgColor
        root.addSubview(setupOverlay)

        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .centerX
        stack.spacing = 14
        stack.translatesAutoresizingMaskIntoConstraints = false
        setupOverlay.addSubview(stack)

        let title = NSTextField(labelWithString: "Obuntu 26.04.1 LTS")
        title.font = NSFont.systemFont(ofSize: 34, weight: .bold)
        title.textColor = .white
        stack.addArrangedSubview(title)

        let subtitle = NSTextField(labelWithString: "Native Apple Silicon VM — zero browser lag, Retina VirtIO GPU, full Super key capture")
        subtitle.font = NSFont.systemFont(ofSize: 14, weight: .regular)
        subtitle.textColor = NSColor(calibratedWhite: 0.68, alpha: 1.0)
        stack.addArrangedSubview(subtitle)

        statusLabel = NSTextField(labelWithString: "Ready to download & boot Obuntu arm64")
        statusLabel.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .medium)
        statusLabel.textColor = NSColor(calibratedRed: 0.78, green: 0.96, blue: 0.38, alpha: 1.0)
        stack.addArrangedSubview(statusLabel)

        detailLabel = NSTextField(labelWithString: "Shared folder: ~/ObuntuShared  •  Disk: 32 GB sparse (uses ~0 MB until written)")
        detailLabel.font = NSFont.systemFont(ofSize: 12)
        detailLabel.textColor = NSColor(calibratedWhite: 0.52, alpha: 1.0)
        stack.addArrangedSubview(detailLabel)

        progressBar = NSProgressIndicator()
        progressBar.style = .bar
        progressBar.isIndeterminate = false
        progressBar.minValue = 0
        progressBar.maxValue = 1
        progressBar.doubleValue = 0
        progressBar.isHidden = true
        progressBar.widthAnchor.constraint(equalToConstant: 420).isActive = true
        stack.addArrangedSubview(progressBar)

        let btnRow = NSStackView()
        btnRow.orientation = .horizontal
        btnRow.spacing = 12

        startButton = NSButton(title: "Start Obuntu", target: self, action: #selector(startClicked))
        startButton.bezelStyle = .rounded
        startButton.controlSize = .large
        startButton.keyEquivalent = "\r"
        btnRow.addArrangedSubview(startButton)

        resetButton = NSButton(title: "Reset VM", target: self, action: #selector(resetVMClicked))
        resetButton.bezelStyle = .rounded
        resetButton.controlSize = .large
        btnRow.addArrangedSubview(resetButton)

        stack.addArrangedSubview(btnRow)

        NSLayoutConstraint.activate([
            stack.centerXAnchor.constraint(equalTo: setupOverlay.centerXAnchor),
            stack.centerYAnchor.constraint(equalTo: setupOverlay.centerYAnchor),
        ])

        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    private func refreshReadyState() {
        let fm = FileManager.default
        let hasISO = fm.fileExists(atPath: localISO.path)
        let hasDisk = fm.fileExists(atPath: diskImage.path)
        if hasISO && hasDisk {
            statusLabel.stringValue = "Obuntu VM ready — click Start to boot natively"
            startButton.title = "Boot Obuntu"
        } else if hasISO {
            statusLabel.stringValue = "ISO cached — click Start to create 32 GB sparse disk & boot"
            startButton.title = "Create & Boot Obuntu"
        } else {
            statusLabel.stringValue = "First run downloads Obuntu 26.04.1 arm64 ISO (~2.0 GB) with SHA-256 check"
            startButton.title = "Download & Start Obuntu"
        }
    }

    @objc private func openSharedFolder() {
        try? FileManager.default.createDirectory(at: sharedFolder, withIntermediateDirectories: true)
        NSWorkspace.shared.open(sharedFolder)
    }

    @objc private func resetVMClicked() {
        let alert = NSAlert()
        alert.messageText = "Reset Obuntu VM Disk?"
        alert.informativeText = "This deletes the virtual disk and EFI NVRAM (the cached ISO is kept) so you can start a fresh install."
        alert.addButton(withTitle: "Reset Disk")
        alert.addButton(withTitle: "Cancel")
        if alert.runModal() == .alertFirstButtonReturn {
            if let running = vm, running.canStop {
                running.stop { _ in }
            }
            vm = nil
            vmView.virtualMachine = nil
            vmView.isHidden = true
            setupOverlay.isHidden = false
            try? FileManager.default.removeItem(at: diskImage)
            try? FileManager.default.removeItem(at: nvramFile)
            refreshReadyState()
        }
    }

    @objc private func startClicked() {
        startButton.isEnabled = false
        if FileManager.default.fileExists(atPath: localISO.path) {
            bootVM()
            return
        }
        progressBar.isHidden = false
        progressBar.doubleValue = 0
        statusLabel.stringValue = "Connecting to GitHub Releases…"
        downloader.onProgress = { [weak self] frac, text in
            self?.progressBar.doubleValue = frac
            self?.statusLabel.stringValue = text
        }
        downloader.onFinish = { [weak self] result in
            guard let self = self else { return }
            switch result {
            case .failure(let err):
                self.statusLabel.stringValue = "Download failed: \(err.localizedDescription)"
                self.startButton.isEnabled = true
                self.progressBar.isHidden = true
            case .success(let file):
                self.verifyChecksumAndBoot(iso: file)
            }
        }
        downloader.download(from: isoURL, to: localISO)
    }

    private func verifyChecksumAndBoot(iso: URL) {
        statusLabel.stringValue = "Verifying SHA-256 checksum…"
        progressBar.isIndeterminate = true
        progressBar.startAnimation(nil)

        DispatchQueue.global(qos: .userInitiated).async {
            var mismatch: String? = "Could not verify the download (SHA256SUMS unavailable). Try again later."
            if let sums = try? String(contentsOf: self.sumsURL, encoding: .utf8) {
                let target = iso.lastPathComponent
                if let line = sums.split(separator: "\n").first(where: { $0.contains(target) }) {
                    let expected = String(line.split(separator: " ").first ?? "").lowercased()
                    if expected.count == 64, let actual = self.sha256(file: iso) {
                        mismatch = actual == expected ? nil : "SHA-256 mismatch! Expected \(expected.prefix(12))…, got \(actual.prefix(12))…"
                    }
                }
            }
            DispatchQueue.main.async {
                self.progressBar.stopAnimation(nil)
                self.progressBar.isIndeterminate = false
                self.progressBar.isHidden = true
                if let err = mismatch {
                    try? FileManager.default.removeItem(at: iso)
                    self.statusLabel.stringValue = err
                    self.startButton.isEnabled = true
                    return
                }
                self.bootVM()
            }
        }
    }

    private func sha256(file: URL) -> String? {
        guard let fh = try? FileHandle(forReadingFrom: file) else { return nil }
        defer { try? fh.close() }
        var hasher = SHA256()
        while true {
            let data = fh.readData(ofLength: 4 * 1024 * 1024)
            if data.isEmpty { break }
            hasher.update(data: data)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }

    private func ensureSparseDisk() throws {
        let fm = FileManager.default
        try fm.createDirectory(at: appSupportDir, withIntermediateDirectories: true)
        try fm.createDirectory(at: sharedFolder, withIntermediateDirectories: true)
        if !fm.fileExists(atPath: diskImage.path) {
            fm.createFile(atPath: diskImage.path, contents: nil)
            let fh = try FileHandle(forWritingTo: diskImage)
            try fh.truncate(atOffset: 32 * 1024 * 1024 * 1024) // 32 GiB sparse
            try fh.close()
        }
    }

    private func loadOrCreateMachineIdentifier() throws -> VZGenericMachineIdentifier {
        if let data = try? Data(contentsOf: machineIdFile),
           let id = VZGenericMachineIdentifier(dataRepresentation: data) {
            return id
        }
        let id = VZGenericMachineIdentifier()
        try id.dataRepresentation.write(to: machineIdFile)
        return id
    }

    private func bootVM() {
        do {
            try ensureSparseDisk()
            let config = VZVirtualMachineConfiguration()

            let hostCPUs = ProcessInfo.processInfo.processorCount
            config.cpuCount = max(2, min(hostCPUs / 2, 6))
            let hostRAM = ProcessInfo.processInfo.physicalMemory
            let targetRAM = min(max(hostRAM / 2, 4 * 1024 * 1024 * 1024), 8 * 1024 * 1024 * 1024)
            config.memorySize = targetRAM

            let platform = VZGenericPlatformConfiguration()
            platform.machineIdentifier = try loadOrCreateMachineIdentifier()
            config.platform = platform

            let efi = VZEFIBootLoader()
            if FileManager.default.fileExists(atPath: nvramFile.path) {
                efi.variableStore = VZEFIVariableStore(url: nvramFile)
            } else {
                efi.variableStore = try VZEFIVariableStore(creatingVariableStoreAt: nvramFile)
            }
            config.bootLoader = efi

            // Storage: 32 GiB VirtIO disk + Obuntu arm64 ISO
            let diskAtt = try VZDiskImageStorageDeviceAttachment(url: diskImage, readOnly: false)
            let isoAtt = try VZDiskImageStorageDeviceAttachment(url: localISO, readOnly: true)
            config.storageDevices = [
                VZVirtioBlockDeviceConfiguration(attachment: diskAtt),
                VZUSBMassStorageDeviceConfiguration(attachment: isoAtt),
            ]

            // Retina VirtIO GPU
            let gfx = VZVirtioGraphicsDeviceConfiguration()
            gfx.scanouts = [VZVirtioGraphicsScanoutConfiguration(widthInPixels: 1920, heightInPixels: 1200)]
            config.graphicsDevices = [gfx]

            // Network (NAT)
            let net = VZVirtioNetworkDeviceConfiguration()
            net.attachment = VZNATNetworkDeviceAttachment()
            config.networkDevices = [net]

            // Audio (Bidirectional)
            let sound = VZVirtioSoundDeviceConfiguration()
            let outStream = VZVirtioSoundDeviceOutputStreamConfiguration()
            outStream.sink = VZHostAudioOutputStreamSink()
            let inStream = VZVirtioSoundDeviceInputStreamConfiguration()
            inStream.source = VZHostAudioInputStreamSource()
            sound.streams = [outStream, inStream]
            config.audioDevices = [sound]

            // Input & Entropy
            config.keyboards = [VZUSBKeyboardConfiguration()]
            config.pointingDevices = [VZUSBScreenCoordinatePointingDeviceConfiguration()]
            config.entropyDevices = [VZVirtioEntropyDeviceConfiguration()]

            // Clipboard sharing via SPICE agent + shared ~/ObuntuShared folder
            let console = VZVirtioConsoleDeviceConfiguration()
            let spicePort = VZVirtioConsolePortConfiguration()
            spicePort.name = VZSpiceAgentPortAttachment.spiceAgentPortName
            let spice = VZSpiceAgentPortAttachment()
            spice.sharesClipboard = true
            spicePort.attachment = spice
            console.ports[0] = spicePort
            config.consoleDevices = [console]

            let fs = VZVirtioFileSystemDeviceConfiguration(tag: "obuntu")
            fs.share = VZSingleDirectoryShare(directory: VZSharedDirectory(url: sharedFolder, readOnly: false))
            config.directorySharingDevices = [fs]

            try config.validate()
            let machine = VZVirtualMachine(configuration: config)
            machine.delegate = self
            self.vm = machine

            vmView.virtualMachine = machine
            setupOverlay.isHidden = true
            vmView.isHidden = false

            machine.start { [weak self] result in
                guard let self = self else { return }
                if case .failure(let err) = result {
                    self.vmView.isHidden = true
                    self.setupOverlay.isHidden = false
                    self.statusLabel.stringValue = "VM start failed: \(err.localizedDescription)"
                    self.startButton.isEnabled = true
                }
            }
        } catch {
            statusLabel.stringValue = "Setup error: \(error.localizedDescription)"
            startButton.isEnabled = true
        }
    }

    func guestDidStop(_ virtualMachine: VZVirtualMachine) {
        vmView.isHidden = true
        setupOverlay.isHidden = false
        startButton.isEnabled = true
        refreshReadyState()
    }

    func virtualMachine(_ virtualMachine: VZVirtualMachine, didStopWithError error: Error) {
        vmView.isHidden = true
        setupOverlay.isHidden = false
        statusLabel.stringValue = "VM stopped: \(error.localizedDescription)"
        startButton.isEnabled = true
    }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
