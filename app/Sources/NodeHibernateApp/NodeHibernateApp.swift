import AppKit
import SwiftUI

@main
struct NodeVacApp: App {
    @StateObject private var appState = AppState()

    init() {
        if let bid = Bundle.main.bundleIdentifier {
            let running = NSRunningApplication.runningApplications(withBundleIdentifier: bid)
            if running.count > 1 {
                for app in running where app != NSRunningApplication.current {
                    app.activate(options: [])
                }
                exit(0)
            }
        }
    }

    var body: some Scene {
        MenuBarExtra {
            MenuBarView(state: appState)
        } label: {
            if let nsImg = NodeVacLogo.menuBarNSImage() {
                Image(nsImage: nsImg)
            } else {
                Label(
                    "NodeVac",
                    systemImage: appState.daemonRunning ? "externaldrive.badge.checkmark" : "externaldrive"
                )
            }
        }
        .menuBarExtraStyle(.window)

        Window("NodeVac", id: "dashboard") {
            DashboardView(state: appState)
        }
        .defaultSize(width: 1140, height: 680)
    }
}
