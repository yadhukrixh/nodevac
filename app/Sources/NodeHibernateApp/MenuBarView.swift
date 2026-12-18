import SwiftUI

struct StatusBadge: View {
    let state: LifecycleState

    var body: some View {
        HStack(spacing: 4) {
            Circle()
                .fill(state.color)
                .frame(width: 6, height: 6)
            Text(state.label)
                .font(.caption2.weight(.semibold))
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 3)
        .foregroundColor(state.color)
        .background(state.color.opacity(0.12))
        .clipShape(Capsule())
    }
}

struct MenuBarView: View {
    @ObservedObject var state: AppState
    @Environment(\.openWindow) private var openWindow
    @State private var confirmHibernateTarget: ProjectModel?
    @State private var filter: QuickFilter = .all

    enum QuickFilter: String, CaseIterable {
        case all = "All"
        case installed = "Installed"
        case hibernated = "Hibernated"
    }

    private var filteredProjects: [ProjectModel] {
        switch filter {
        case .all:
            return state.projects
        case .installed:
            return state.projects.filter { $0.nodeModulesExists }
        case .hibernated:
            return state.projects.filter { !$0.nodeModulesExists }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            headerSection
            metricsSection
            filterBar
            projectsSection
            Divider()
            footerSection
        }
        .padding(14)
        .frame(width: 460)
        .onAppear {
            state.refresh()
        }
        .confirmationDialog(
            "Vacuum \(confirmHibernateTarget?.name ?? "project")?",
            isPresented: Binding(
                get: { confirmHibernateTarget != nil },
                set: { if !$0 { confirmHibernateTarget = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Remove node_modules", role: .destructive) {
                if let target = confirmHibernateTarget {
                    state.hibernateProject(target)
                }
                confirmHibernateTarget = nil
            }
            Button("Cancel", role: .cancel) {
                confirmHibernateTarget = nil
            }
        } message: {
            if let t = confirmHibernateTarget {
                Text("Deletes \(t.path)/node_modules (\(ByteFormatting.string(t.reclaimableBytes))). Manifests, lockfiles, and source files remain intact.")
            }
        }
    }

    private var headerSection: some View {
        HStack(spacing: 10) {
            NodeVacLogoView(size: 28)

            VStack(alignment: .leading, spacing: 1) {
                Text("NodeVac")
                    .font(.system(size: 15, weight: .semibold))
                HStack(spacing: 5) {
                    Circle()
                        .fill(statusDotColor)
                        .frame(width: 6, height: 6)
                    Text(statusText)
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
            }

            Spacer()

            if state.daemonRunning {
                Button {
                    var updated = state.config
                    updated.daemonPaused.toggle()
                    state.updateConfig(updated)
                } label: {
                    Label(
                        state.config.daemonPaused ? "Resume" : "Pause",
                        systemImage: state.config.daemonPaused ? "play.fill" : "pause.fill"
                    )
                    .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            } else {
                Button("Start Engine") {
                    state.startDaemon()
                }
                .buttonStyle(.borderedProminent)
                .tint(NodeVacTheme.brand)
                .controlSize(.small)
            }
        }
    }

    private var statusDotColor: Color {
        if !state.daemonRunning { return .red }
        return state.config.daemonPaused ? .orange : NodeVacTheme.brand
    }

    private var statusText: String {
        if !state.daemonRunning { return "Engine stopped" }
        return state.config.daemonPaused ? "Monitoring paused" : "Monitoring active"
    }

    private var metricsSection: some View {
        HStack(spacing: 10) {
            metricCard(
                title: "Installed",
                value: ByteFormatting.string(state.overview.totalAllocatedBytes),
                subtitle: "\(state.overview.activeCount) active · \(state.overview.idleCount) idle",
                accent: .primary
            )
            metricCard(
                title: "Reclaimed",
                value: ByteFormatting.string(state.overview.totalReclaimedBytes),
                subtitle: "\(state.overview.hibernatedCount) hibernated of \(state.overview.totalProjects)",
                accent: NodeVacTheme.brand
            )
        }
    }

    private func metricCard(title: String, value: String, subtitle: String, accent: Color) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title.uppercased())
                .font(.system(size: 10, weight: .semibold))
                .foregroundColor(.secondary)
            Text(value)
                .font(.system(size: 18, weight: .bold).monospacedDigit())
                .foregroundColor(accent)
            Text(subtitle)
                .font(.caption2)
                .foregroundColor(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(10)
        .background(NodeVacTheme.cardBackground)
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
        )
        .cornerRadius(10)
    }

    private var filterBar: some View {
        HStack(spacing: 6) {
            ForEach(QuickFilter.allCases, id: \.self) { item in
                Button {
                    filter = item
                } label: {
                    Text(item.rawValue)
                        .font(.caption.weight(filter == item ? .semibold : .regular))
                        .padding(.horizontal, 10)
                        .padding(.vertical, 4)
                        .background(filter == item ? NodeVacTheme.brandSoft : Color.clear)
                        .foregroundColor(filter == item ? NodeVacTheme.brand : .secondary)
                        .clipShape(Capsule())
                }
                .buttonStyle(.plain)
            }
            Spacer()
            if state.overview.errorCount > 0 {
                Label("\(state.overview.errorCount) issue", systemImage: "exclamationmark.triangle.fill")
                    .font(.caption2.weight(.medium))
                    .foregroundColor(.red)
            }
        }
    }

    private var projectsSection: some View {
        Group {
            if filteredProjects.isEmpty {
                VStack(spacing: 10) {
                    Image(systemName: state.projects.isEmpty ? "folder.badge.plus" : "line.3.horizontal.decrease.circle")
                        .font(.system(size: 32, weight: .light))
                        .foregroundColor(state.projects.isEmpty ? NodeVacTheme.brand : .secondary)

                    Text(state.projects.isEmpty ? "No projects registered yet" : "No \(filter.rawValue.lowercased()) projects")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(.primary)

                    Text(
                        state.projects.isEmpty
                            ? "Scan a development folder to monitor and reclaim space from idle node_modules."
                            : "There are currently no projects matching this filter."
                    )
                    .font(.caption)
                    .foregroundColor(.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 300)

                    if state.projects.isEmpty {
                        Button("Scan Development Folder…") {
                            NSApp.activate(ignoringOtherApps: true)
                            state.chooseFolderAndScan()
                        }
                        .buttonStyle(.borderedProminent)
                        .tint(NodeVacTheme.brand)
                        .controlSize(.small)
                        .padding(.top, 2)
                    } else {
                        Button("Show All Projects") {
                            filter = .all
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .padding(.top, 2)
                    }
                }
                .padding(20)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(NodeVacTheme.cardBackground.opacity(0.75))
                .overlay(
                    RoundedRectangle(cornerRadius: 10)
                        .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
                )
                .cornerRadius(10)
            } else {
                ScrollView {
                    VStack(spacing: 6) {
                        ForEach(filteredProjects) { proj in
                            projectRow(proj)
                        }
                    }
                    .frame(maxWidth: .infinity)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(height: 300)
    }

    private func projectRow(_ proj: ProjectModel) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(proj.name)
                        .font(.system(size: 13, weight: .medium))
                        .lineLimit(1)
                    StatusBadge(state: proj.state)
                }
                Text(projectSubtitle(proj))
                    .font(.caption2)
                    .foregroundColor(.secondary)
                    .lineLimit(1)
            }

            Spacer()

            if state.busyProjectIds.contains(proj.id) {
                ProgressView()
                    .controlSize(.small)
            } else if proj.state == .hibernated || (proj.state == .error && !proj.nodeModulesExists) {
                Button("Wake") {
                    state.wakeProject(proj)
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            } else if proj.nodeModulesExists && proj.state != .unavailable && proj.state != .active {
                Button("Vacuum") {
                    confirmHibernateTarget = proj
                }
                .controlSize(.small)
                .buttonStyle(.bordered)
            }
        }
        .padding(.vertical, 7)
        .padding(.horizontal, 10)
        .background(NodeVacTheme.cardBackground)
        .overlay(
            RoundedRectangle(cornerRadius: 8)
                .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
        )
        .cornerRadius(8)
    }

    private func projectSubtitle(_ proj: ProjectModel) -> String {
        let sizeText = proj.nodeModulesExists
            ? ByteFormatting.string(proj.allocatedBytes)
            : (proj.lastReclaimedBytes > 0 ? "Saved \(ByteFormatting.string(proj.lastReclaimedBytes))" : "Hibernated")
        return "\(proj.packageManager.displayName) · \(sizeText) · \(TimeFormatting.relative(proj.lastActivityAt))"
    }

    private var footerSection: some View {
        HStack(spacing: 8) {
            Button {
                NSApp.activate(ignoringOtherApps: true)
                openWindow(id: "dashboard")
            } label: {
                Label("Open Dashboard", systemImage: "macwindow")
            }
            .buttonStyle(.borderedProminent)
            .tint(NodeVacTheme.brand)
            .controlSize(.small)

            Button("Scan…") {
                NSApp.activate(ignoringOtherApps: true)
                state.chooseFolderAndScan()
            }
            .buttonStyle(.bordered)
            .controlSize(.small)

            Spacer()

            Button {
                state.refresh()
            } label: {
                Image(systemName: "arrow.clockwise")
            }
            .buttonStyle(.borderless)
            .help("Refresh")

            Button("Quit") {
                NSApp.terminate(nil)
            }
            .buttonStyle(.borderless)
            .controlSize(.small)
            .foregroundColor(.secondary)
        }
    }
}
