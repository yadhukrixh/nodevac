import AppKit
import Foundation
import UserNotifications

@MainActor
final class AppState: ObservableObject {
    @Published var daemonRunning = false
    @Published var daemonPid: UInt32 = 0
    @Published var daemonUptimeSecs: UInt64 = 0
    @Published var config: AppConfigModel = .defaultValue
    @Published var overview: OverviewStatsModel = .empty
    @Published var projects: [ProjectModel] = []
    @Published var watchRoots: [WatchRootModel] = []
    @Published var logs: [OperationLogModel] = []
    @Published var shellInstalled = false
    @Published var launchAtLoginEnabled = false
    @Published var busyProjectIds: Set<Int64> = []
    @Published var bannerError: String?
    @Published var bannerInfo: String?

    private var timer: Timer?
    private var previousStates: [Int64: LifecycleState] = [:]

    private let launchAgentLabel = "com.nodevac.daemon"
    private let appLaunchAgentLabel = "com.nodevac.app"
    private let shellOptOutKey = "nodevac.shellIntegrationUserDisabled"

    init() {
        setupNotificationsIfBundled()
        ensureDaemonRunningOnLaunch()
        refresh()
        refreshLocalStatuses()
        ensureShellIntegrationOnLaunch()
        startPolling()
    }

    deinit {
        timer?.invalidate()
    }

    private func setupNotificationsIfBundled() {
        guard Bundle.main.bundleIdentifier != nil else { return }
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    private func postNotification(title: String, body: String) {
        guard Bundle.main.bundleIdentifier != nil else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        let request = UNNotificationRequest(
            identifier: UUID().uuidString,
            content: content,
            trigger: nil
        )
        UNUserNotificationCenter.current().add(request)
    }

    func startPolling() {
        timer?.invalidate()
        let newTimer = Timer(timeInterval: 5.0, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.refresh()
            }
        }
        RunLoop.main.add(newTimer, forMode: .common)
        timer = newTimer
    }

    func bundledExecutableURL(named name: String) -> URL? {
        if let macOSDir = Bundle.main.executableURL?.deletingLastPathComponent() {
            let candidate = macOSDir.appendingPathComponent(name)
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        let aliases = name == "node-hibernate" ? ["nodevac", "node-hibernate"] : [name]
        let home = FileManager.default.homeDirectoryForCurrentUser
        for alias in aliases {
            for fallback in [
                home.appendingPathComponent(".local/bin/\(alias)"),
                URL(fileURLWithPath: "/usr/local/bin/\(alias)"),
            ] {
                if FileManager.default.isExecutableFile(atPath: fallback.path) {
                    return fallback
                }
            }
        }
        return nil
    }

    func ensureDaemonRunningOnLaunch() {
        if (try? IPCClient.shared.sendStatus()) != nil {
            return
        }
        startDaemon()
    }

    func startDaemon() {
        guard let daemonURL = bundledExecutableURL(named: "node-hibernated") else {
            bannerError = "Could not locate node-hibernated binary."
            return
        }
        let proc = Process()
        proc.executableURL = daemonURL
        proc.standardInput = FileHandle.nullDevice
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        do {
            try proc.run()
            for delay in [0.25, 0.75, 1.5] {
                DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                    guard let self, !self.daemonRunning else { return }
                    self.refresh()
                }
            }
        } catch {
            bannerError = "Failed to start background daemon: \(error.localizedDescription)"
        }
    }

    func stopDaemon() {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendShutdown() }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res {
                    self?.bannerError = err.localizedDescription
                }
                self?.daemonRunning = false
                self?.refresh()
            }
        }
    }

    func refresh() {
        DispatchQueue.global(qos: .utility).async {
            let statusResult = Result { try IPCClient.shared.sendStatus() }
            let logsResult = Result { try IPCClient.shared.sendListLogs(limit: 40) }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch statusResult {
                case .success(let st):
                    self.daemonRunning = st.running
                    self.daemonPid = st.pid
                    self.daemonUptimeSecs = st.uptimeSecs
                    self.config = st.config
                    self.overview = st.overview
                    self.watchRoots = st.watchRoots
                    self.detectAndNotifyTransitions(newProjects: st.projects)
                    self.projects = st.projects
                case .failure(let err):
                    self.daemonRunning = false
                    if case .socketNotFound = err as? IPCError {
                        // Normal when daemon is stopped
                    } else if FileManager.default.fileExists(atPath: IPCClient.shared.socketPath) {
                        self.bannerError = err.localizedDescription
                    }
                }
                if case .success(let fetchedLogs) = logsResult {
                    self.logs = fetchedLogs
                }
            }
        }
    }

    private func detectAndNotifyTransitions(newProjects: [ProjectModel]) {
        if previousStates.isEmpty {
            for p in newProjects { previousStates[p.id] = p.state }
            return
        }
        for p in newProjects {
            let old = previousStates[p.id]
            if let old, old != p.state {
                if p.state == .hibernated && config.notifyOnHibernate {
                    postNotification(
                        title: "Hibernated \(p.name)",
                        body: "Reclaimed \(ByteFormatting.string(p.lastReclaimedBytes))."
                    )
                } else if old == .restoring && (p.state == .idle || p.state == .active) && config.notifyOnRestore {
                    postNotification(
                        title: "Restored \(p.name)",
                        body: "Dependencies are ready (\(p.packageCount) packages)."
                    )
                } else if p.state == .error && config.notifyOnError {
                    postNotification(
                        title: "Error in \(p.name)",
                        body: p.lastError ?? "Operation failed."
                    )
                }
            }
            previousStates[p.id] = p.state
        }
    }

    func scanDirectory(_ url: URL, trusted: Bool = true) {
        let path = url.path
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendScanRoot(path: path, trusted: trusted) }
            DispatchQueue.main.async { [weak self] in
                switch res {
                case .success(let report):
                    self?.bannerInfo = "Scanned \(report.scannedRoot): \(report.discovered) new, \(report.updated) updated."
                    self?.bannerError = nil
                    self?.refresh()
                case .failure(let err):
                    self?.bannerError = err.localizedDescription
                }
            }
        }
    }

    func registerSingleProject(_ url: URL, trusted: Bool = true) {
        let path = url.path
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendRegisterProject(path: path, trusted: trusted) }
            DispatchQueue.main.async { [weak self] in
                switch res {
                case .success(let p):
                    self?.bannerInfo = "Registered \(p.name)."
                    self?.bannerError = nil
                    self?.refresh()
                case .failure(let err):
                    self?.bannerError = err.localizedDescription
                }
            }
        }
    }

    func hibernateProject(_ project: ProjectModel) {
        busyProjectIds.insert(project.id)
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendHibernate(id: project.id) }
            DispatchQueue.main.async { [weak self] in
                self?.busyProjectIds.remove(project.id)
                switch res {
                case .success(let updated):
                    self?.bannerInfo = "Hibernated \(updated.name) (reclaimed \(ByteFormatting.string(updated.lastReclaimedBytes)))."
                    self?.bannerError = nil
                    self?.refresh()
                case .failure(let err):
                    self?.bannerError = err.localizedDescription
                    self?.refresh()
                }
            }
        }
    }

    func wakeProject(_ project: ProjectModel) {
        busyProjectIds.insert(project.id)
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendWake(id: project.id, trust: true) }
            DispatchQueue.main.async { [weak self] in
                self?.busyProjectIds.remove(project.id)
                switch res {
                case .success(let updated):
                    self?.bannerInfo = "Restored \(updated.name) (\(updated.packageCount) packages)."
                    self?.bannerError = nil
                    self?.refresh()
                case .failure(let err):
                    self?.bannerError = err.localizedDescription
                    self?.refresh()
                }
            }
        }
    }

    func refreshProject(_ project: ProjectModel) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendRefresh(id: project.id) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res {
                    self?.bannerError = err.localizedDescription
                }
                self?.refresh()
            }
        }
    }

    func toggleExclude(_ project: ProjectModel) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendSetExclude(id: project.id, excluded: !project.excludedAuto) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func toggleTrusted(_ project: ProjectModel) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendSetTrusted(id: project.id, trusted: !project.isTrusted) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func setProjectThreshold(_ project: ProjectModel, seconds: Int64?) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendSetThreshold(id: project.id, seconds: seconds) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func protectProject(_ project: ProjectModel, minutes: Int64) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendProtect(id: project.id, minutes: minutes) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func removeProject(_ project: ProjectModel) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendRemoveProject(id: project.id) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func removeWatchRoot(_ root: WatchRootModel) {
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendRemoveWatchRoot(path: root.path) }
            DispatchQueue.main.async { [weak self] in
                if case .failure(let err) = res { self?.bannerError = err.localizedDescription }
                self?.refresh()
            }
        }
    }

    func updateConfig(_ newConfig: AppConfigModel) {
        config = newConfig
        DispatchQueue.global(qos: .userInitiated).async {
            let res = Result { try IPCClient.shared.sendSetConfig(newConfig) }
            DispatchQueue.main.async { [weak self] in
                switch res {
                case .success(let saved):
                    self?.config = saved
                case .failure(let err):
                    self?.bannerError = err.localizedDescription
                }
            }
        }
    }

    func openProjectFolder(_ project: ProjectModel) {
        NSWorkspace.shared.open(URL(fileURLWithPath: project.path, isDirectory: true))
    }

    func chooseFolderAndScan() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.message = "Select a development directory to scan for Node.js projects"
        panel.prompt = "Scan Folder"
        if panel.runModal() == .OK, let url = panel.url {
            scanDirectory(url)
        }
    }

    func chooseFolderAndRegisterProject() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.message = "Select a Node.js project folder containing package.json"
        panel.prompt = "Register Project"
        if panel.runModal() == .OK, let url = panel.url {
            registerSingleProject(url)
        }
    }

    // MARK: - Shell Integration & LaunchAgent

    func refreshLocalStatuses() {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let scriptPath = IPCClient.shared.appSupportDirectory.appendingPathComponent("nodevac.zsh")
        let zshrcPath = home.appendingPathComponent(".zshrc")
        let zshrcContent = (try? String(contentsOf: zshrcPath, encoding: .utf8)) ?? ""
        shellInstalled = FileManager.default.fileExists(atPath: scriptPath.path)
            && (zshrcContent.contains("# >>> NodeVac >>>") || zshrcContent.contains("# >>> Node Hibernate >>>"))

        let agentPlist = home.appendingPathComponent("Library/LaunchAgents/\(launchAgentLabel).plist")
        launchAtLoginEnabled = FileManager.default.fileExists(atPath: agentPlist.path)
    }

    func ensureShellIntegrationOnLaunch() {
        guard !UserDefaults.standard.bool(forKey: shellOptOutKey) else { return }
        let wasInstalled = shellInstalled
        let msg = wasInstalled ? nil : "Auto-restore enabled for new zsh terminals (run 'source ~/.zshrc' in open tabs)."
        runCliTool(args: ["shell-install"], successMessage: msg)
    }

    func installShellIntegration() {
        UserDefaults.standard.set(false, forKey: shellOptOutKey)
        runCliTool(
            args: ["shell-install"],
            successMessage: "Zsh shell integration installed. Open a new terminal tab or run 'source ~/.zshrc'."
        )
    }

    func uninstallShellIntegration() {
        UserDefaults.standard.set(true, forKey: shellOptOutKey)
        runCliTool(args: ["shell-uninstall"], successMessage: "Zsh shell integration removed.")
    }

    private func runCliTool(args: [String], successMessage: String?) {
        guard let cli = bundledExecutableURL(named: "node-hibernate") else {
            bannerError = "node-hibernate CLI binary not found."
            return
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = cli
            proc.arguments = args
            let errPipe = Pipe()
            proc.standardError = errPipe
            do {
                try proc.run()
                proc.waitUntilExit()
                DispatchQueue.main.async { [weak self] in
                    if proc.terminationStatus == 0 {
                        if let successMessage {
                            self?.bannerInfo = successMessage
                        }
                        self?.bannerError = nil
                    } else {
                        let data = errPipe.fileHandleForReading.readDataToEndOfFile()
                        let msg = String(data: data, encoding: .utf8) ?? "Command failed"
                        self?.bannerError = msg.trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                    self?.refreshLocalStatuses()
                }
            } catch {
                DispatchQueue.main.async { [weak self] in
                    self?.bannerError = error.localizedDescription
                }
            }
        }
    }

    func setLaunchAtLogin(_ enabled: Bool) {
        let home = FileManager.default.homeDirectoryForCurrentUser
        let agentsDir = home.appendingPathComponent("Library/LaunchAgents", isDirectory: true)
        let daemonPlist = agentsDir.appendingPathComponent("\(launchAgentLabel).plist")
        let appPlist = agentsDir.appendingPathComponent("\(appLaunchAgentLabel).plist")

        if enabled {
            guard let daemonURL = bundledExecutableURL(named: "node-hibernated") else {
                bannerError = "Cannot enable LaunchAgent: node-hibernated binary missing."
                return
            }
            try? FileManager.default.createDirectory(at: agentsDir, withIntermediateDirectories: true)

            let daemonDict: [String: Any] = [
                "Label": launchAgentLabel,
                "ProgramArguments": [daemonURL.path],
                "RunAtLoad": true,
                "KeepAlive": ["SuccessfulExit": false],
                "StandardOutPath": home.appendingPathComponent("Library/Logs/NodeVac/launchd-stdout.log").path,
                "StandardErrorPath": home.appendingPathComponent("Library/Logs/NodeVac/launchd-stderr.log").path,
            ]
            writePlist(daemonDict, to: daemonPlist)
            runLaunchctl(["load", "-w", daemonPlist.path])

            if let appExec = Bundle.main.executableURL, Bundle.main.bundleIdentifier != nil {
                let appDict: [String: Any] = [
                    "Label": appLaunchAgentLabel,
                    "ProgramArguments": [appExec.path],
                    "RunAtLoad": true,
                ]
                writePlist(appDict, to: appPlist)
            }
            bannerInfo = "Enabled LaunchAgent background startup at login."
        } else {
            if FileManager.default.fileExists(atPath: daemonPlist.path) {
                runLaunchctl(["unload", "-w", daemonPlist.path])
                try? FileManager.default.removeItem(at: daemonPlist)
            }
            if FileManager.default.fileExists(atPath: appPlist.path) {
                try? FileManager.default.removeItem(at: appPlist)
            }
            bannerInfo = "Disabled launch at login."
        }
        refreshLocalStatuses()
    }

    private func writePlist(_ dict: [String: Any], to url: URL) {
        if let data = try? PropertyListSerialization.data(fromPropertyList: dict, format: .xml, options: 0) {
            try? data.write(to: url)
        }
    }

    private func runLaunchctl(_ args: [String]) {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/bin/launchctl")
        proc.arguments = args
        try? proc.run()
        proc.waitUntilExit()
    }
}
