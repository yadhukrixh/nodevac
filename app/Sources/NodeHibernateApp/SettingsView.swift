import SwiftUI

struct SettingsView: View {
    @ObservedObject var state: AppState

    private let presets: [(String, Int64)] = [
        ("15 minutes", 900),
        ("30 minutes", 1800),
        ("1 hour", 3600),
        ("3 hours", 10800),
        ("6 hours", 21600),
        ("12 hours", 43200),
        ("24 hours", 86400),
    ]

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Text("Settings")
                    .font(.title3.weight(.semibold))

                settingsCard("Automatic Hibernation") {
                    Toggle(
                        "Enable automatic dependency vacuuming",
                        isOn: Binding(
                            get: { state.config.autoHibernateEnabled },
                            set: { val in
                                var c = state.config
                                c.autoHibernateEnabled = val
                                state.updateConfig(c)
                            }
                        )
                    )

                    HStack {
                        Text("Default inactivity threshold")
                        Spacer()
                        Picker(
                            "",
                            selection: Binding(
                                get: { state.config.defaultInactivitySecs },
                                set: { val in
                                    var c = state.config
                                    c.defaultInactivitySecs = val
                                    state.updateConfig(c)
                                }
                            )
                        ) {
                            ForEach(presets, id: \.1) { label, secs in
                                Text(label).tag(secs)
                            }
                        }
                        .frame(width: 160)
                    }
                }

                settingsCard("Background Engine & Startup") {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text("Background Engine")
                            Text(state.daemonRunning ? "Running (PID \(state.daemonPid))" : "Stopped")
                                .font(.caption)
                                .foregroundColor(state.daemonRunning ? NodeVacTheme.brand : .red)
                        }
                        Spacer()
                        if state.daemonRunning {
                            Button("Stop Engine") {
                                state.stopDaemon()
                            }
                        } else {
                            Button("Start Engine") {
                                state.startDaemon()
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(NodeVacTheme.brand)
                        }
                    }

                    Toggle(
                        "Launch at login (user LaunchAgent)",
                        isOn: Binding(
                            get: { state.launchAtLoginEnabled },
                            set: { enabled in state.setLaunchAtLogin(enabled) }
                        )
                    )
                }

                settingsCard("Zsh Shell Integration (Auto-Restore)") {
                    HStack(alignment: .center) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(state.shellInstalled ? "Installed in ~/.zshrc" : "Not installed")
                                .font(.subheadline.weight(.medium))
                            Text("Automatically restores hibernated projects on npm, pnpm, yarn, npx, and node commands inside zsh. IDE task runners or absolute paths are not intercepted.")
                                .font(.caption)
                                .foregroundColor(.secondary)
                        }
                        Spacer()
                        if state.shellInstalled {
                            Button("Remove Integration", role: .destructive) {
                                state.uninstallShellIntegration()
                            }
                        } else {
                            Button("Install Integration") {
                                state.installShellIntegration()
                            }
                            .buttonStyle(.borderedProminent)
                            .tint(NodeVacTheme.brand)
                        }
                    }
                }

                settingsCard("Notifications") {
                    Toggle(
                        "Notify when a project is auto-hibernated",
                        isOn: Binding(
                            get: { state.config.notifyOnHibernate },
                            set: { val in
                                var c = state.config
                                c.notifyOnHibernate = val
                                state.updateConfig(c)
                            }
                        )
                    )
                    Toggle(
                        "Notify when dependencies are restored",
                        isOn: Binding(
                            get: { state.config.notifyOnRestore },
                            set: { val in
                                var c = state.config
                                c.notifyOnRestore = val
                                state.updateConfig(c)
                            }
                        )
                    )
                    Toggle(
                        "Notify on lifecycle errors",
                        isOn: Binding(
                            get: { state.config.notifyOnError },
                            set: { val in
                                var c = state.config
                                c.notifyOnError = val
                                state.updateConfig(c)
                            }
                        )
                    )
                }

                settingsCard("Watched Development Folders") {
                    if state.watchRoots.isEmpty {
                        Text("No scan directories registered yet.")
                            .font(.caption)
                            .foregroundColor(.secondary)
                    } else {
                        ForEach(state.watchRoots) { root in
                            HStack {
                                Image(systemName: "folder.fill")
                                    .foregroundColor(NodeVacTheme.brand)
                                    .font(.caption)
                                Text(root.path)
                                    .font(.caption)
                                Spacer()
                                Button("Remove") {
                                    state.removeWatchRoot(root)
                                }
                                .controlSize(.small)
                            }
                        }
                    }
                    Button("Add & Scan Folder…") {
                        state.chooseFolderAndScan()
                    }
                    .controlSize(.small)
                }
            }
            .padding(18)
        }
    }

    private func settingsCard<Content: View>(_ title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundColor(.secondary)
            content()
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(NodeVacTheme.cardBackground)
        .overlay(
            RoundedRectangle(cornerRadius: 10)
                .stroke(NodeVacTheme.subtleBorder, lineWidth: 1)
        )
        .cornerRadius(10)
    }
}
