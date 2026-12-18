import SwiftUI

struct DashboardView: View {
    @ObservedObject var state: AppState
    @State private var selectedSection: SidebarSection = .projects
    @State private var selectedProjectId: Int64?
    @State private var stateFilter: StateFilter = .all
    @State private var searchText = ""
    @State private var confirmHibernateProject: ProjectModel?
    @State private var confirmRemoveProject: ProjectModel?

    enum SidebarSection: String, CaseIterable, Identifiable {
        case projects = "Projects"
        case logs = "Activity"
        case settings = "Settings"

        var id: String { rawValue }
        var icon: String {
            switch self {
            case .projects: return "square.grid.2x2"
            case .logs: return "clock.arrow.circlepath"
            case .settings: return "gearshape"
            }
        }
    }

    enum StateFilter: String, CaseIterable {
        case all = "All"
        case active = "Active"
        case idle = "Idle"
        case hibernated = "Hibernated"
        case error = "Issues"
    }

    private var filteredProjects: [ProjectModel] {
        state.projects.filter { proj in
            let matchesState: Bool = {
                switch stateFilter {
                case .all: return true
                case .active: return proj.state == .active
                case .idle: return proj.state == .idle
                case .hibernated: return proj.state == .hibernated
                case .error: return proj.state == .error || proj.state == .unavailable
                }
            }()
            if !matchesState { return false }
            let q = searchText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if q.isEmpty { return true }
            return proj.name.lowercased().contains(q) || proj.path.lowercased().contains(q)
        }
    }

    private var selectedProject: ProjectModel? {
        filteredProjects.first { $0.id == selectedProjectId }
            ?? state.projects.first { $0.id == selectedProjectId }
            ?? filteredProjects.first
    }

    var body: some View {
        HStack(spacing: 0) {
            sidebar
            Divider()
            VStack(spacing: 0) {
                if let err = state.bannerError {
                    banner(text: err, color: .red) { state.bannerError = nil }
                } else if let info = state.bannerInfo {
                    banner(text: info, color: NodeVacTheme.brand) { state.bannerInfo = nil }
                }

                switch selectedSection {
                case .projects:
                    projectsWorkspace
                case .logs:
                    logsWorkspace
                case .settings:
                    SettingsView(state: state)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Color(nsColor: .windowBackgroundColor))
        }
        .frame(minWidth: 1020, minHeight: 620)
        .confirmationDialog(
            "Vacuum \(confirmHibernateProject?.name ?? "project")?",
            isPresented: Binding(
                get: { confirmHibernateProject != nil },
                set: { if !$0 { confirmHibernateProject = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Remove node_modules", role: .destructive) {
                if let p = confirmHibernateProject {
                    state.hibernateProject(p)
                }
                confirmHibernateProject = nil
            }
            Button("Cancel", role: .cancel) {
                confirmHibernateProject = nil
            }
        } message: {
            if let p = confirmHibernateProject {
                Text("Deletes \(p.path)/node_modules (\(ByteFormatting.string(p.reclaimableBytes)) reclaimable). package.json, lockfiles, git data, and source files stay untouched.")
            }
        }
        .confirmationDialog(
            "Remove \(confirmRemoveProject?.name ?? "project") from NodeVac?",
            isPresented: Binding(
                get: { confirmRemoveProject != nil },
                set: { if !$0 { confirmRemoveProject = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Remove from Manager", role: .destructive) {
                if let p = confirmRemoveProject {
                    state.removeProject(p)
                }
                confirmRemoveProject = nil
            }
            Button("Cancel", role: .cancel) {
                confirmRemoveProject = nil
            }
        } message: {
            Text("Removes the project from NodeVac's index only. Your files on disk are never deleted.")
        }
    }

    // MARK: - Sidebar

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                NodeVacLogoView(size: 32)
                VStack(alignment: .leading, spacing: 1) {
                    Text("NodeVac")
                        .font(.system(size: 16, weight: .bold))
                    Text("Dependency Vacuum")
                        .font(.caption2)
                        .foregroundColor(.secondary)
                }
            }
            .padding(.horizontal, 6)
            .padding(.top, 6)

            VStack(spacing: 4) {
                ForEach(SidebarSection.allCases) { section in
                    sidebarButton(section)
                }
            }

            Spacer()

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Circle()
                        .fill(state.daemonRunning ? (state.config.daemonPaused ? Color.orange : NodeVacTheme.brand) : Color.red)
                        .frame(width: 7, height: 7)
                    Text(
                        state.daemonRunning
                            ? (state.config.daemonPaused ? "Engine Paused" : "Engine Active")
                            : "Engine Stopped"
                    )
                    .font(.caption.weight(.medium))
                }
                if state.daemonRunning {
                    Text("PID \(state.daemonPid) · \(state.watchRoots.count) watch root(s)")
                        .font(.caption2)
                        .foregroundColor(.secondary)
                }
                if !state.shellInstalled {
                    Button {
                        selectedSection = .settings
                    } label: {
                        Label("Enable Zsh Auto-Restore", systemImage: "terminal")
                            .font(.caption2.weight(.medium))
                    }
                    .buttonStyle(.plain)
                    .foregroundColor(.orange)
                }
                HStack(spacing: 6) {
                    Button("Scan…") {
                        state.chooseFolderAndScan()
                    }
                    .controlSize(.small)
                    .buttonStyle(.borderedProminent)
                    .tint(NodeVacTheme.brand)

                    Button {
                        state.refresh()
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .controlSize(.small)
                    .buttonStyle(.bordered)
                }
            }
            .padding(10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(NodeVacTheme.cardBackground)
            .overlay(
                RoundedRectangle(cornerRadius: 10)
                    .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
            )
            .cornerRadius(10)
        }
        .padding(14)
        .frame(width: 210)
        .background(Color(nsColor: .underPageBackgroundColor))
    }

    private func sidebarButton(_ section: SidebarSection) -> some View {
        let isSelected = selectedSection == section
        return Button {
            selectedSection = section
        } label: {
            HStack(spacing: 9) {
                Image(systemName: section.icon)
                    .font(.system(size: 13, weight: .medium))
                    .frame(width: 18)
                Text(section.rawValue)
                    .font(.system(size: 13, weight: isSelected ? .semibold : .regular))
                Spacer()
                if section == .projects {
                    Text("\(state.overview.totalProjects)")
                        .font(.caption2.monospacedDigit())
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1)
                        .background(Color.primary.opacity(0.08))
                        .clipShape(Capsule())
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(isSelected ? NodeVacTheme.brandSoft : Color.clear)
            .foregroundColor(isSelected ? NodeVacTheme.brand : .primary)
            .cornerRadius(8)
        }
        .buttonStyle(.plain)
    }

    private func banner(text: String, color: Color, dismiss: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Image(systemName: color == .red ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundColor(color)
                .font(.caption)
            Text(text)
                .font(.caption)
                .foregroundColor(color)
            Spacer()
            Button("Dismiss", action: dismiss)
                .buttonStyle(.borderless)
                .font(.caption)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 8)
        .background(color.opacity(0.09))
    }

    // MARK: - Projects Workspace

    private var projectsWorkspace: some View {
        VStack(spacing: 0) {
            kpiHeaderStrip
            Divider()
            filterToolbar
            Divider()
            HSplitView {
                projectListPane
                    .frame(minWidth: 360, idealWidth: 400)
                inspectorPane
                    .frame(minWidth: 460)
            }
        }
    }

    private var kpiHeaderStrip: some View {
        HStack(spacing: 12) {
            kpiCard(
                title: "Installed Storage",
                value: ByteFormatting.string(state.overview.totalAllocatedBytes),
                detail: "\(ByteFormatting.string(state.overview.totalReclaimableBytes)) reclaimable",
                tint: .primary
            )
            kpiCard(
                title: "Space Reclaimed",
                value: ByteFormatting.string(state.overview.totalReclaimedBytes),
                detail: "\(state.overview.hibernatedCount) project(s) hibernated",
                tint: NodeVacTheme.brand
            )
            kpiCard(
                title: "Active / Idle",
                value: "\(state.overview.activeCount) / \(state.overview.idleCount)",
                detail: "Protected while running",
                tint: .orange
            )
            kpiCard(
                title: "Attention",
                value: "\(state.overview.errorCount + state.overview.unavailableCount)",
                detail: "\(state.overview.errorCount) error · \(state.overview.unavailableCount) offline",
                tint: (state.overview.errorCount > 0) ? .red : .secondary
            )
        }
        .padding(14)
    }

    private func kpiCard(title: String, value: String, detail: String, tint: Color) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .font(.caption2.weight(.medium))
                .foregroundColor(.secondary)
            Text(value)
                .font(.system(size: 19, weight: .bold).monospacedDigit())
                .foregroundColor(tint)
            Text(detail)
                .font(.caption2)
                .foregroundColor(.secondary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(11)
        .background(NodeVacTheme.cardBackground)
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
        )
        .cornerRadius(10)
    }

    private var filterToolbar: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundColor(.secondary)
                    .font(.caption)
                TextField("Search projects or paths…", text: $searchText)
                    .textFieldStyle(.plain)
                    .font(.subheadline)
                if !searchText.isEmpty {
                    Button {
                        searchText = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundColor(.secondary)
                            .font(.caption)
                    }
                    .buttonStyle(.plain)
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(NodeVacTheme.cardBackground)
            .overlay(
                RoundedRectangle(cornerRadius: 8)
                    .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
            )
            .cornerRadius(8)
            .frame(maxWidth: 260)

            HStack(spacing: 4) {
                ForEach(StateFilter.allCases, id: \.self) { item in
                    Button {
                        stateFilter = item
                    } label: {
                        Text(item.rawValue)
                            .font(.caption.weight(stateFilter == item ? .semibold : .regular))
                            .padding(.horizontal, 9)
                            .padding(.vertical, 4)
                            .background(stateFilter == item ? NodeVacTheme.brandSoft : Color.clear)
                            .foregroundColor(stateFilter == item ? NodeVacTheme.brand : .secondary)
                            .clipShape(Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }

            Spacer()

            Button("Add Project…") {
                state.chooseFolderAndRegisterProject()
            }
            .controlSize(.small)
            .buttonStyle(.bordered)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
    }

    private var projectListPane: some View {
        Group {
            if filteredProjects.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: state.projects.isEmpty ? "folder.badge.plus" : "magnifyingglass")
                        .font(.system(size: 36, weight: .light))
                        .foregroundColor(state.projects.isEmpty ? NodeVacTheme.brand : .secondary)

                    Text(state.projects.isEmpty ? "No Projects Registered" : "No Matching Projects")
                        .font(.headline)
                        .foregroundColor(.primary)

                    Text(
                        state.projects.isEmpty
                            ? "Scan a workspace folder or add a project to track and reclaim dependency storage."
                            : "No projects match your current search or filter."
                    )
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 260)

                    if state.projects.isEmpty {
                        Button("Scan Folder…") {
                            state.chooseFolderAndScan()
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(NodeVacTheme.brand)
                        .controlSize(.small)
                    } else {
                        Button("Clear Filters") {
                            searchText = ""
                            stateFilter = .all
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    }
                }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: 6) {
                        ForEach(filteredProjects) { proj in
                            let isSelected = selectedProject?.id == proj.id
                            Button {
                                selectedProjectId = proj.id
                            } label: {
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 3) {
                                        HStack(spacing: 6) {
                                            Text(proj.name)
                                                .font(.system(size: 13, weight: .semibold))
                                                .foregroundColor(.primary)
                                                .lineLimit(1)
                                            if proj.isMonorepo {
                                                Text("Monorepo")
                                                    .font(.system(size: 10, weight: .medium))
                                                    .padding(.horizontal, 5)
                                                    .padding(.vertical, 1)
                                                    .background(Color.purple.opacity(0.14))
                                                    .foregroundColor(.purple)
                                                    .cornerRadius(4)
                                            }
                                        }
                                        Text(proj.path)
                                            .font(.caption2)
                                            .foregroundColor(.secondary)
                                            .lineLimit(1)
                                    }

                                    Spacer()

                                    VStack(alignment: .trailing, spacing: 3) {
                                        StatusBadge(state: proj.state)
                                        Text(
                                            proj.nodeModulesExists
                                                ? ByteFormatting.string(proj.allocatedBytes)
                                                : (proj.lastReclaimedBytes > 0
                                                    ? "Saved \(ByteFormatting.string(proj.lastReclaimedBytes))"
                                                    : "0 B")
                                        )
                                        .font(.caption2.monospacedDigit())
                                        .foregroundColor(.secondary)
                                    }
                                }
                                .padding(10)
                                .background(isSelected ? NodeVacTheme.brandSoft : NodeVacTheme.cardBackground)
                                .overlay(
                                    RoundedRectangle(cornerRadius: 9)
                                        .stroke(
                                            isSelected ? NodeVacTheme.brand.opacity(0.5) : NodeVacTheme.subtleBorder,
                                            lineWidth: 1
                                        )
                                )
                                .cornerRadius(9)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(12)
                }
            }
        }
    }

    private var inspectorPane: some View {
        Group {
            if let proj = selectedProject {
                projectDetailView(proj)
            } else {
                VStack(spacing: 10) {
                    NodeVacLogoView(size: 44)
                    Text("Select a project to inspect storage and lifecycle")
                        .font(.subheadline)
                        .foregroundColor(.secondary)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    private func projectDetailView(_ proj: ProjectModel) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                // Hero Header
                HStack(alignment: .top, spacing: 12) {
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(spacing: 8) {
                            Text(proj.name)
                                .font(.title2.weight(.bold))
                            StatusBadge(state: proj.state)
                        }
                        Text(proj.canonicalPath)
                            .font(.caption)
                            .foregroundColor(.secondary)
                            .textSelection(.enabled)
                    }

                    Spacer()

                    HStack(spacing: 8) {
                        if state.busyProjectIds.contains(proj.id) {
                            ProgressView().controlSize(.small)
                        } else if proj.state == .hibernated || (proj.state == .error && !proj.nodeModulesExists) {
                            Button("Wake Up") {
                                state.wakeProject(proj)
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(NodeVacTheme.brand)
                        }
                        if proj.nodeModulesExists && proj.state != .active && proj.state != .unavailable {
                            Button("Vacuum") {
                                confirmHibernateProject = proj
                            }
                            .buttonStyle(.bordered)
                        }
                        Button {
                            state.openProjectFolder(proj)
                        } label: {
                            Image(systemName: "folder")
                        }
                        .buttonStyle(.bordered)
                        .help("Open in Finder")
                    }
                }
                .padding(14)
                .background(NodeVacTheme.cardBackground)
                .overlay(
                    RoundedRectangle(cornerRadius: 12)
                        .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
                )
                .cornerRadius(12)

                if let err = proj.lastError {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("Action Required", systemImage: "exclamationmark.triangle.fill")
                            .font(.caption.weight(.semibold))
                            .foregroundColor(.red)
                        Text(err)
                            .font(.caption)
                            .textSelection(.enabled)
                        HStack(spacing: 8) {
                            Button("Refresh Stats") {
                                state.refreshProject(proj)
                            }
                            .controlSize(.small)
                            Button("Retry Wake Up") {
                                state.wakeProject(proj)
                            }
                            .controlSize(.small)
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color.red.opacity(0.08))
                    .overlay(RoundedRectangle(cornerRadius: 10).stroke(Color.red.opacity(0.25), lineWidth: 1))
                    .cornerRadius(10)
                }

                if let mono = proj.monorepoReason {
                    Label("Excluded from auto-hibernation: \(mono)", systemImage: "square.stack.3d.up")
                        .font(.caption)
                        .foregroundColor(.purple)
                        .padding(10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.purple.opacity(0.08))
                        .cornerRadius(8)
                }

                // 2-Column Detail Cards
                HStack(alignment: .top, spacing: 12) {
                    detailCard(title: "Storage & Toolchain") {
                        keyValueRow("Package Manager", proj.packageManager.displayName)
                        keyValueRow("Lockfile", proj.lockfileType.displayName)
                        keyValueRow("Allocated on Disk", ByteFormatting.string(proj.allocatedBytes))
                        keyValueRow("Logical Size", ByteFormatting.string(proj.logicalBytes))
                        keyValueRow("Est. Reclaimable", ByteFormatting.string(proj.reclaimableBytes))
                        keyValueRow("Packages", "\(proj.packageCount)")
                        keyValueRow("Volume Mount", proj.mountPoint)
                        keyValueRow("Links", linkSummary(proj))
                    }

                    detailCard(title: "Activity & Lifecycle") {
                        keyValueRow("Last Activity", TimeFormatting.absolute(proj.lastActivityAt))
                        keyValueRow("Last Hibernated", TimeFormatting.absolute(proj.lastHibernatedAt))
                        keyValueRow("Last Restored", TimeFormatting.absolute(proj.lastRestoredAt))
                        keyValueRow("Last Saved", ByteFormatting.string(proj.lastReclaimedBytes))
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Active Processes")
                                .font(.caption2)
                                .foregroundColor(.secondary)
                            Text(proj.activeProcesses.isEmpty ? "None detected" : proj.activeProcesses.joined(separator: "\n"))
                                .font(.caption2)
                                .foregroundColor(proj.activeProcesses.isEmpty ? .secondary : NodeVacTheme.brand)
                                .textSelection(.enabled)
                        }
                        .padding(.top, 4)
                    }
                }

                // Controls Card
                detailCard(title: "Project Controls") {
                    VStack(alignment: .leading, spacing: 10) {
                        Toggle(
                            "Exclude from automatic hibernation",
                            isOn: Binding(
                                get: { proj.excludedAuto },
                                set: { _ in state.toggleExclude(proj) }
                            )
                        )
                        .disabled(proj.isMonorepo)

                        Toggle(
                            "Trust project for automatic shell restoration",
                            isOn: Binding(
                                get: { proj.isTrusted },
                                set: { _ in state.toggleTrusted(proj) }
                            )
                        )

                        HStack {
                            Text("Inactivity threshold:")
                                .font(.caption)
                                .foregroundColor(.secondary)
                            Picker(
                                "",
                                selection: Binding(
                                    get: { proj.inactivityThresholdSecs ?? 0 },
                                    set: { val in
                                        state.setProjectThreshold(proj, seconds: val == 0 ? nil : val)
                                    }
                                )
                            ) {
                                Text("Global Default").tag(Int64(0))
                                Text("15 minutes").tag(Int64(900))
                                Text("30 minutes").tag(Int64(1800))
                                Text("1 hour").tag(Int64(3600))
                                Text("3 hours").tag(Int64(10800))
                                Text("6 hours").tag(Int64(21600))
                                Text("12 hours").tag(Int64(43200))
                                Text("24 hours").tag(Int64(86400))
                            }
                            .frame(width: 170)
                        }

                        Divider()

                        HStack(spacing: 8) {
                            if let until = proj.protectedUntil, until > Int64(Date().timeIntervalSince1970) {
                                Text("Protected until \(TimeFormatting.absolute(until))")
                                    .font(.caption)
                                    .foregroundColor(NodeVacTheme.brand)
                                Button("Clear Protection") {
                                    state.protectProject(proj, minutes: 0)
                                }
                                .controlSize(.small)
                            } else {
                                Button("Protect for 1 Hour") {
                                    state.protectProject(proj, minutes: 60)
                                }
                                .controlSize(.small)
                            }

                            Button("Refresh Stats") {
                                state.refreshProject(proj)
                            }
                            .controlSize(.small)

                            Spacer()

                            Button("Remove from Manager", role: .destructive) {
                                confirmRemoveProject = proj
                            }
                            .controlSize(.small)
                        }
                    }
                }
            }
            .padding(14)
        }
    }

    private func detailCard<Content: View>(title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundColor(.secondary)
            content()
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(NodeVacTheme.cardBackground)
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
        )
        .cornerRadius(10)
    }

    private func keyValueRow(_ key: String, _ value: String) -> some View {
        HStack {
            Text(key)
                .font(.caption)
                .foregroundColor(.secondary)
            Spacer()
            Text(value)
                .font(.caption.weight(.medium).monospacedDigit())
        }
    }

    private func linkSummary(_ proj: ProjectModel) -> String {
        var tags: [String] = []
        if proj.hasSymlinks { tags.append("Symlinks") }
        if proj.hasHardlinks { tags.append("Hardlinks") }
        return tags.isEmpty ? "Standard files" : tags.joined(separator: ", ")
    }

    // MARK: - Activity Workspace

    private var logsWorkspace: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Activity History")
                    .font(.title3.weight(.semibold))
                Spacer()
                Button("Refresh") {
                    state.refresh()
                }
                .controlSize(.small)
            }
            .padding(16)
            Divider()

            if state.logs.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: "clock.arrow.circlepath")
                        .font(.system(size: 38, weight: .light))
                        .foregroundColor(.secondary)
                    Text("No Activity Yet")
                        .font(.headline)
                    Text("Project scans, dependency vacuuming, and automatic restorations will appear here.")
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 320)
                }
                .padding(24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: 6) {
                        ForEach(state.logs) { log in
                            HStack(spacing: 12) {
                                Image(systemName: logIcon(log.operation, status: log.status))
                                    .foregroundColor(log.status == "error" ? .red : NodeVacTheme.brand)
                                    .frame(width: 20)

                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 6) {
                                        Text(log.projectName)
                                            .font(.subheadline.weight(.medium))
                                        Text(log.operation.uppercased())
                                            .font(.system(size: 10, weight: .semibold))
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 2)
                                            .background(Color.primary.opacity(0.06))
                                            .cornerRadius(4)
                                    }
                                    Text(log.message)
                                        .font(.caption)
                                        .foregroundColor(log.status == "error" ? .red : .secondary)
                                }

                                Spacer()

                                Text(TimeFormatting.absolute(log.createdAt))
                                    .font(.caption2.monospacedDigit())
                                    .foregroundColor(.secondary)
                            }
                            .padding(10)
                            .background(NodeVacTheme.cardBackground)
                            .overlay(
                                RoundedRectangle(cornerRadius: 8)
                                    .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
                            )
                            .cornerRadius(8)
                        }
                    }
                    .padding(14)
                }
            }
        }
    }

    private func logIcon(_ op: String, status: String) -> String {
        if status == "error" { return "exclamationmark.triangle.fill" }
        switch op {
        case "hibernate": return "sparkles"
        case "wake": return "arrow.clockwise.circle.fill"
        case "register": return "plus.circle.fill"
        default: return "checkmark.circle.fill"
        }
    }
}
