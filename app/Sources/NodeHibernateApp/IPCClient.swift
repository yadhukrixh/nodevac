import Foundation
import Darwin

enum IPCError: LocalizedError {
    case socketNotFound(String)
    case connectionFailed(String)
    case protocolError(String)
    case serverError(String)

    var errorDescription: String? {
        switch self {
        case .socketNotFound(let p): return "Daemon is not running (socket missing at \(p))."
        case .connectionFailed(let msg): return "Failed to connect to background daemon: \(msg)"
        case .protocolError(let msg): return "IPC protocol error: \(msg)"
        case .serverError(let msg): return msg
        }
    }
}

private struct AnyCodableEnvelope<T: Decodable>: Decodable {
    let ok: Bool
    let error: String?
    let data: IpcDataEnvelope<T>?
}

private struct IpcDataEnvelope<T: Decodable>: Decodable {
    let kind: String
    let payload: T?
}

final class IPCClient {
    static let shared = IPCClient()

    var appSupportDirectory: URL {
        for key in ["NODEVAC_DATA_DIR", "NODE_HIBERNATE_DATA_DIR"] {
            if let custom = ProcessInfo.processInfo.environment[key], !custom.isEmpty {
                return URL(fileURLWithPath: custom, isDirectory: true)
            }
        }
        return FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/NodeVac", isDirectory: true)
    }

    var socketPath: String {
        appSupportDirectory.appendingPathComponent("daemon.sock").path
    }

    func send<T: Decodable>(request: [String: Any], timeoutSecs: Int = 15, expectPayload: Bool = true) throws -> T {
        let path = socketPath
        guard FileManager.default.fileExists(atPath: path) else {
            throw IPCError.socketNotFound(path)
        }

        let fd = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else {
            throw IPCError.connectionFailed(String(cString: strerror(errno)))
        }
        defer { Darwin.close(fd) }

        var tv = timeval(tv_sec: timeoutSecs, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
        var wtv = timeval(tv_sec: 5, tv_usec: 0)
        setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &wtv, socklen_t(MemoryLayout<timeval>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(path.utf8CString)
        guard pathBytes.count <= MemoryLayout.size(ofValue: addr.sun_path) else {
            throw IPCError.connectionFailed("Socket path too long")
        }
        withUnsafeMutableBytes(of: &addr.sun_path) { rawPtr in
            pathBytes.withUnsafeBytes { srcPtr in
                rawPtr.copyMemory(from: srcPtr)
            }
        }

        let connectRc = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { sockPtr in
                Darwin.connect(fd, sockPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard connectRc == 0 else {
            throw IPCError.connectionFailed(String(cString: strerror(errno)))
        }

        let payloadData = try JSONSerialization.data(withJSONObject: request)
        var lineData = payloadData
        lineData.append(0x0A)

        try lineData.withUnsafeBytes { rawBuf in
            guard let base = rawBuf.baseAddress else { return }
            var totalSent = 0
            while totalSent < rawBuf.count {
                let sent = Darwin.write(fd, base.advanced(by: totalSent), rawBuf.count - totalSent)
                if sent <= 0 {
                    throw IPCError.connectionFailed("Failed writing IPC request")
                }
                totalSent += sent
            }
        }

        var responseBytes = Data()
        var chunk = [UInt8](repeating: 0, count: 4096)
        while true {
            let n = Darwin.read(fd, &chunk, chunk.count)
            if n > 0 {
                responseBytes.append(chunk, count: n)
                if chunk[0..<n].contains(0x0A) {
                    break
                }
            } else if n == 0 {
                break
            } else {
                throw IPCError.connectionFailed("Failed reading IPC response: \(String(cString: strerror(errno)))")
            }
        }

        guard !responseBytes.isEmpty else {
            throw IPCError.protocolError("Empty response from daemon")
        }

        let envelope = try JSONDecoder().decode(AnyCodableEnvelope<T>.self, from: responseBytes)
        if !envelope.ok {
            throw IPCError.serverError(envelope.error ?? "Unknown error")
        }
        if !expectPayload, let empty = EmptyPayload() as? T {
            return empty
        }
        guard let payload = envelope.data?.payload else {
            throw IPCError.protocolError("Missing response payload")
        }
        return payload
    }

    func sendStatus() throws -> DaemonStatusModel {
        try send(request: ["op": "status"])
    }

    func sendScanRoot(path: String, trusted: Bool) throws -> ScanReportModel {
        try send(request: ["op": "scan_root", "path": path, "trusted": trusted], timeoutSecs: 30)
    }

    func sendRegisterProject(path: String, trusted: Bool) throws -> ProjectModel {
        try send(request: ["op": "register_project", "path": path, "trusted": trusted], timeoutSecs: 15)
    }

    func sendRemoveProject(id: Int64) throws {
        let _: OkMessage = try send(request: ["op": "remove_project", "project_id": id])
    }

    func sendRemoveWatchRoot(path: String) throws {
        let _: OkMessage = try send(request: ["op": "remove_watch_root", "path": path])
    }

    func sendHibernate(id: Int64) throws -> ProjectModel {
        try send(request: ["op": "hibernate", "project_id": id, "is_auto": false], timeoutSecs: 30)
    }

    func sendWake(id: Int64, trust: Bool = true) throws -> ProjectModel {
        try send(request: ["op": "wake", "project_id": id, "is_auto": false, "trust": trust], timeoutSecs: 620)
    }

    func sendRefresh(id: Int64) throws -> ProjectModel {
        try send(request: ["op": "refresh_project", "project_id": id], timeoutSecs: 20)
    }

    func sendSetExclude(id: Int64, excluded: Bool) throws -> ProjectModel {
        try send(request: ["op": "set_exclude", "project_id": id, "excluded": excluded])
    }

    func sendSetTrusted(id: Int64, trusted: Bool) throws -> ProjectModel {
        try send(request: ["op": "set_trusted", "project_id": id, "trusted": trusted])
    }

    func sendSetThreshold(id: Int64, seconds: Int64?) throws -> ProjectModel {
        var req: [String: Any] = ["op": "set_threshold", "project_id": id]
        req["threshold_secs"] = seconds as Any
        return try send(request: req)
    }

    func sendProtect(id: Int64, minutes: Int64) throws -> ProjectModel {
        try send(request: ["op": "protect_project", "project_id": id, "minutes": minutes])
    }

    func sendSetConfig(_ config: AppConfigModel) throws -> AppConfigModel {
        let encoded = try JSONEncoder().encode(config)
        let dict = try JSONSerialization.jsonObject(with: encoded) as? [String: Any] ?? [:]
        return try send(request: ["op": "set_config", "config": dict])
    }

    func sendListLogs(limit: Int = 50) throws -> [OperationLogModel] {
        try send(request: ["op": "list_logs", "limit": limit])
    }

    func sendShutdown() throws {
        let _: OkMessage = try send(request: ["op": "shutdown"])
    }
}

struct OkMessage: Decodable {
    let message: String
}

struct EmptyPayload: Decodable {}
