import AppKit
import Foundation
import SwiftUI

enum NodeVacTheme {
    static let brand = Color(red: 0.18, green: 0.51, blue: 0.24)
    static let brandSoft = Color(red: 0.18, green: 0.51, blue: 0.24).opacity(0.14)
    static let cardBackground = Color(nsColor: .controlBackgroundColor)
    static let subtleBorder = Color.primary.opacity(0.08)
}

enum NodeVacLogo {
    static func loadImage(named name: String) -> NSImage? {
        guard let resURL = Bundle.main.resourceURL else { return nil }
        let url = resURL.appendingPathComponent(name)
        return NSImage(contentsOf: url)
    }

    static func menuBarNSImage() -> NSImage? {
        if let img = loadImage(named: "menubar-icon@2x.png") ?? loadImage(named: "menubar-icon.png") {
            img.size = NSSize(width: 20, height: 20)
            img.isTemplate = false
            return img
        }
        return nil
    }
}

struct NodeVacLogoView: View {
    var size: CGFloat = 28

    var body: some View {
        if let nsImg = NodeVacLogo.loadImage(named: "nodevac-logo.png") {
            Image(nsImage: nsImg)
                .resizable()
                .interpolation(.high)
                .aspectRatio(contentMode: .fit)
                .frame(width: size, height: size)
        } else {
            Image(systemName: "hexagon.fill")
                .font(.system(size: size * 0.85))
                .foregroundColor(NodeVacTheme.brand)
                .frame(width: size, height: size)
        }
    }
}

enum LifecycleState: String, Codable, CaseIterable {
    case active = "ACTIVE"
    case idle = "IDLE"
    case hibernating = "HIBERNATING"
    case hibernated = "HIBERNATED"
    case restoring = "RESTORING"
    case error = "ERROR"
    case unavailable = "UNAVAILABLE"

    var label: String {
        switch self {
        case .active: return "Active"
        case .idle: return "Idle"
        case .hibernating: return "Hibernating"
        case .hibernated: return "Hibernated"
        case .restoring: return "Restoring"
        case .error: return "Error"
        case .unavailable: return "Unavailable"
        }
    }

    var color: Color {
        switch self {
        case .active: return .green
        case .idle: return .orange
        case .hibernated: return .blue
        case .hibernating, .restoring, .unavailable: return .secondary
        case .error: return .red
        }
    }

    var symbolName: String {
        switch self {
        case .active: return "bolt.circle.fill"
        case .idle: return "clock.fill"
        case .hibernated: return "moon.zzz.fill"
        case .hibernating: return "arrow.down.circle"
        case .restoring: return "arrow.clockwise.circle"
        case .error: return "exclamationmark.triangle.fill"
        case .unavailable: return "externaldrive.badge.xmark"
        }
    }
}

enum PackageManagerKind: String, Codable {
    case npm
    case pnpm
    case yarnClassic = "yarn_classic"
    case yarnBerry = "yarn_berry"
    case ambiguous
    case unknown

    var displayName: String {
        switch self {
        case .npm: return "npm"
        case .pnpm: return "pnpm"
        case .yarnClassic: return "Yarn Classic"
        case .yarnBerry: return "Yarn Berry"
        case .ambiguous: return "Ambiguous"
        case .unknown: return "Unknown"
        }
    }
}

enum LockfileKind: String, Codable {
    case packageLock = "package_lock"
    case pnpmLock = "pnpm_lock"
    case yarnLock = "yarn_lock"
    case multiple
    case none

    var displayName: String {
        switch self {
        case .packageLock: return "package-lock.json"
        case .pnpmLock: return "pnpm-lock.yaml"
        case .yarnLock: return "yarn.lock"
        case .multiple: return "Multiple lockfiles"
        case .none: return "No lockfile"
        }
    }
}

struct ProjectModel: Codable, Identifiable, Hashable {
    let id: Int64
    let name: String
    let path: String
    let canonicalPath: String
    let volumeId: String
    let mountPoint: String
    let packageManager: PackageManagerKind
    let lockfileType: LockfileKind
    let state: LifecycleState
    let nodeModulesExists: Bool
    let logicalBytes: UInt64
    let allocatedBytes: UInt64
    let reclaimableBytes: UInt64
    let lastReclaimedBytes: UInt64
    let packageCount: UInt64
    let hasSymlinks: Bool
    let hasHardlinks: Bool
    let lastActivityAt: Int64
    let lastHibernatedAt: Int64?
    let lastRestoredAt: Int64?
    let inactivityThresholdSecs: Int64?
    let excludedAuto: Bool
    let protectedUntil: Int64?
    let isMonorepo: Bool
    let monorepoReason: String?
    let isTrusted: Bool
    let lastError: String?
    let activeProcesses: [String]
    let createdAt: Int64
    let updatedAt: Int64

    enum CodingKeys: String, CodingKey {
        case id, name, path
        case canonicalPath = "canonical_path"
        case volumeId = "volume_id"
        case mountPoint = "mount_point"
        case packageManager = "package_manager"
        case lockfileType = "lockfile_type"
        case state
        case nodeModulesExists = "node_modules_exists"
        case logicalBytes = "logical_bytes"
        case allocatedBytes = "allocated_bytes"
        case reclaimableBytes = "reclaimable_bytes"
        case lastReclaimedBytes = "last_reclaimed_bytes"
        case packageCount = "package_count"
        case hasSymlinks = "has_symlinks"
        case hasHardlinks = "has_hardlinks"
        case lastActivityAt = "last_activity_at"
        case lastHibernatedAt = "last_hibernated_at"
        case lastRestoredAt = "last_restored_at"
        case inactivityThresholdSecs = "inactivity_threshold_secs"
        case excludedAuto = "excluded_auto"
        case protectedUntil = "protected_until"
        case isMonorepo = "is_monorepo"
        case monorepoReason = "monorepo_reason"
        case isTrusted = "is_trusted"
        case lastError = "last_error"
        case activeProcesses = "active_processes"
        case createdAt = "created_at"
        case updatedAt = "updated_at"
    }
}

struct WatchRootModel: Codable, Identifiable, Hashable {
    let id: Int64
    let path: String
    let createdAt: Int64

    enum CodingKeys: String, CodingKey {
        case id, path
        case createdAt = "created_at"
    }
}

struct OperationLogModel: Codable, Identifiable {
    let id: Int64
    let projectId: Int64?
    let projectName: String
    let operation: String
    let status: String
    let bytesDelta: Int64
    let message: String
    let createdAt: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case projectId = "project_id"
        case projectName = "project_name"
        case operation, status
        case bytesDelta = "bytes_delta"
        case message
        case createdAt = "created_at"
    }
}

struct AppConfigModel: Codable, Equatable {
    var autoHibernateEnabled: Bool
    var defaultInactivitySecs: Int64
    var monitorIntervalSecs: UInt64
    var installTimeoutSecs: UInt64
    var notifyOnHibernate: Bool
    var notifyOnRestore: Bool
    var notifyOnError: Bool
    var daemonPaused: Bool

    enum CodingKeys: String, CodingKey {
        case autoHibernateEnabled = "auto_hibernate_enabled"
        case defaultInactivitySecs = "default_inactivity_secs"
        case monitorIntervalSecs = "monitor_interval_secs"
        case installTimeoutSecs = "install_timeout_secs"
        case notifyOnHibernate = "notify_on_hibernate"
        case notifyOnRestore = "notify_on_restore"
        case notifyOnError = "notify_on_error"
        case daemonPaused = "daemon_paused"
    }

    static let defaultValue = AppConfigModel(
        autoHibernateEnabled: true,
        defaultInactivitySecs: 1800,
        monitorIntervalSecs: 10,
        installTimeoutSecs: 600,
        notifyOnHibernate: true,
        notifyOnRestore: true,
        notifyOnError: true,
        daemonPaused: false
    )
}

struct OverviewStatsModel: Codable {
    let totalProjects: Int
    let activeCount: Int
    let idleCount: Int
    let hibernatedCount: Int
    let unavailableCount: Int
    let errorCount: Int
    let totalLogicalBytes: UInt64
    let totalAllocatedBytes: UInt64
    let totalReclaimableBytes: UInt64
    let totalReclaimedBytes: UInt64

    enum CodingKeys: String, CodingKey {
        case totalProjects = "total_projects"
        case activeCount = "active_count"
        case idleCount = "idle_count"
        case hibernatedCount = "hibernated_count"
        case unavailableCount = "unavailable_count"
        case errorCount = "error_count"
        case totalLogicalBytes = "total_logical_bytes"
        case totalAllocatedBytes = "total_allocated_bytes"
        case totalReclaimableBytes = "total_reclaimable_bytes"
        case totalReclaimedBytes = "total_reclaimed_bytes"
    }

    static let empty = OverviewStatsModel(
        totalProjects: 0, activeCount: 0, idleCount: 0, hibernatedCount: 0,
        unavailableCount: 0, errorCount: 0, totalLogicalBytes: 0,
        totalAllocatedBytes: 0, totalReclaimableBytes: 0, totalReclaimedBytes: 0
    )
}

struct DaemonStatusModel: Codable {
    let running: Bool
    let pid: UInt32
    let uptimeSecs: UInt64
    let config: AppConfigModel
    let overview: OverviewStatsModel
    let projects: [ProjectModel]
    let watchRoots: [WatchRootModel]

    enum CodingKeys: String, CodingKey {
        case running, pid, config, overview, projects
        case uptimeSecs = "uptime_secs"
        case watchRoots = "watch_roots"
    }
}

struct ScanReportModel: Codable {
    let scannedRoot: String
    let discovered: Int
    let updated: Int
    let skippedMonorepo: Int

    enum CodingKeys: String, CodingKey {
        case scannedRoot = "scanned_root"
        case discovered, updated
        case skippedMonorepo = "skipped_monorepo"
    }
}

enum ByteFormatting {
    static func string(_ bytes: UInt64) -> String {
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        formatter.allowedUnits = [.useBytes, .useKB, .useMB, .useGB]
        return formatter.string(fromByteCount: Int64(min(bytes, UInt64(Int64.max))))
    }
}

enum TimeFormatting {
    static func relative(_ unix: Int64?) -> String {
        guard let unix, unix > 0 else { return "Never" }
        let date = Date(timeIntervalSince1970: TimeInterval(unix))
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        return formatter.localizedString(for: date, relativeTo: Date())
    }

    static func absolute(_ unix: Int64?) -> String {
        guard let unix, unix > 0 else { return "Never" }
        let date = Date(timeIntervalSince1970: TimeInterval(unix))
        let formatter = DateFormatter()
        formatter.dateStyle = .short
        formatter.timeStyle = .short
        return formatter.string(from: date)
    }
}
