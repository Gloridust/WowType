// WebDAV 数据同步（Linux 的 settings/wowtype-config「同步」页、fcitx5 插件的定时同步在 macOS 的对应层）。
//
// 这个文件只放不依赖 AppKit 的东西：wowtype-sync 的路径和命令行参数、状态文件（webdav.json）
// 的读写、状态的文字、同步密钥/密码文件 0600 的读写，以及「保存前合并」用的文件时间戳。
// 设置窗口（SettingsSync.swift）和输入法进程（AppState.startDataSync）都用这里；按键测试在 Linux 上也能编。
//
// 秘密永远不进命令行：密码用 --pass-file 指向 0600 临时文件，密钥用 --import-file；
// webdav-key --show 是唯一会把密钥打印出来的动作（用户明确点了「显示」）。

import Foundation
#if canImport(Glibc)
import Glibc
#else
import Darwin
#endif

/// 文件的 (大小, 修改时间)；文件不在是 nil。用来看文件改了没有。
struct FileStamp: Equatable {
    let size: UInt64
    let modified: Date

    init?(_ path: String) {
        // 自带词库是指向安装包的链接：看链接指向的文件
        let real = URL(fileURLWithPath: path).resolvingSymlinksInPath().path
        guard let attrs = try? FileManager.default.attributesOfItem(atPath: real),
              let modified = attrs[.modificationDate] as? Date
        else {
            return nil
        }
        size = (attrs[.size] as? NSNumber)?.uint64Value ?? 0
        self.modified = modified
    }
}

/// 一个用户数据文件的修改时间。用来区分「外面的进程（wowtype-sync）改了文件」和「刚才自己存盘写了文件」：
/// 后台存盘是异步的，排队时文件还没变；只有 save_wait 说写完了，当前时间才是自己写下的。
/// 和 Linux 的 fcitx5-addon/src/data_sync.h 的 SaveStamp 一样。
struct SaveStamp: Equatable {
    private(set) var stamp: FileStamp?
    private(set) var pending = false

    init() {}

    /// 载入完成（或者合并外部改动以后）：记下文件时间。
    mutating func recordLoaded(_ current: FileStamp?) {
        stamp = current
        pending = false
    }

    /// 排了一次后台存盘：写没写完还不知道。
    mutating func queueSelfSave() {
        pending = true
    }

    /// 后台存盘已经确认写完：现在的文件就是我们刚写下的。没排过存盘时什么也不做（返回 false）。
    @discardableResult
    mutating func finishSelfSave(_ current: FileStamp?) -> Bool {
        guard pending else { return false }
        stamp = current
        pending = false
        return true
    }

    /// 后台存盘写失败了：别把当前（可能没写成的）文件时间当成自己的，下次存再试。
    mutating func cancelSelfSave() {
        pending = false
    }

    /// 磁盘上的时间和上次载入/写完的不一样：是外面的进程改了。
    func changed(_ current: FileStamp?) -> Bool {
        current != stamp
    }
}

/// 保存前合并：文件在外部改过（同步工具刚写好）就先 load 回内存（核心的 load 是合并语义），再存，
/// 免得把同步来的词盖掉。返回这次有没有读回来。
enum SaveMerge {
    @discardableResult
    static func mergeIfChanged(stamp: inout SaveStamp, path: String, load: (String) -> Int) -> Bool {
        let current = FileStamp(path)
        guard stamp.changed(current) else { return false }
        guard let current else {
            // 文件被外面删了/还没出现：记下，下次出现时再合并。
            stamp.recordLoaded(nil)
            return false
        }
        let loaded = load(path)
        guard loaded >= 0 else { return false }
        stamp.recordLoaded(current)
        return true
    }
}

/// 自动同步的启停闸门。`stop()` 和「起子进程」用同一把锁：已经排进队列的 spawn 在 stop 以后
/// 不会再启动 wowtype-sync（不能留下退出后还在写 user.tsv 的孤儿进程）。每开始一次是一代，
/// 旧一代的 token 在 stop 或下一次 start 以后都算死了。
final class DataSyncGate {
    private let lock = NSLock()
    private var generation = 0
    private var running = false

    /// 开始（已经开着就沿用当前这一代）。返回这一代的 token。
    func start() -> Int {
        lock.lock()
        defer { lock.unlock() }
        if !running {
            running = true
            generation += 1
        }
        return generation
    }

    /// 现在这一代的 token；停着是 nil。
    func token() -> Int? {
        lock.lock()
        defer { lock.unlock() }
        return running ? generation : nil
    }

    func isAlive(_ token: Int) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return running && generation == token
    }

    /// 和 stop 互斥地执行 body；只有这一代还活着才执行。返回执行了没有。
    @discardableResult
    func whileAlive(_ token: Int, _ body: () -> Void) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard running && generation == token else { return false }
        body()
        return true
    }

    /// 停止，并在锁里执行 body（用来原子地取走正在跑的子进程）。返回时更早的 whileAlive 都已经返回，
    /// 之后的 whileAlive 都不会再执行。
    @discardableResult
    func stop<T>(_ body: () -> T) -> T {
        lock.lock()
        running = false
        generation += 1
        defer { lock.unlock() }
        return body()
    }
}

/// wowtype-sync（WebDAV 数据同步的命令行）的参数、状态文件和状态文字。
enum WebDavSync {
    /// 安装包里 helper 的位置。不能用 path(forAuxiliaryExecutable:)：它只找 Contents/MacOS。
    static let helperSubpath = "Contents/Helpers/wowtype-sync"

    static func helperPath(bundleURL: URL) -> String {
        bundleURL.appendingPathComponent(helperSubpath).path
    }

    static func defaultHelperPath() -> String {
        helperPath(bundleURL: Bundle.main.bundleURL)
    }

    /// `wowtype-sync <action> --state … --data-dir … --conf …`，webdav-set 再带地址、用户名和自签名开关。
    /// 密码、同步密钥永远不放命令行：调用方用 extra 传 --pass-file / --import-file 指向 0600 临时文件。
    static func command(action: String, helper: String = WebDavSync.defaultHelperPath(),
                        statePath: String, dataDir: String, configPath: String,
                        url: String? = nil, user: String? = nil, insecure: Bool = false,
                        extra: [String] = []) -> [String] {
        var args = [helper, action, "--state", statePath, "--data-dir", dataDir, "--conf", configPath]
        if action == "webdav-set" {
            let cleanURL = publicURL(url ?? "")
            let cleanUser = (user ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !cleanURL.isEmpty { args += ["--url", cleanURL] }
            if !cleanUser.isEmpty { args += ["--user", cleanUser] }
            if insecure { args.append("--insecure") }
        }
        args += extra
        return args
    }

    /// 自动同步：启动/定时各跑一次；真要不要同步由命令行看 webdav.json 的 next_due_ms 决定。
    static func dataSyncCommand(startup: Bool, helper: String = WebDavSync.defaultHelperPath(),
                                statePath: String, dataDir: String, configPath: String) -> [String] {
        [helper, "webdav-dict-sync", startup ? "--startup" : "--periodic",
         "--state", statePath, "--data-dir", dataDir, "--conf", configPath]
    }

    /// 去掉地址里的 userinfo（user:pass@host）：CLI 会拒绝这种地址，界面也不该显示或传它。
    static func publicURL(_ url: String) -> String {
        let text = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let schemeEnd = text.range(of: "://") else { return text }
        let scheme = text[..<schemeEnd.lowerBound]
        let rest = text[schemeEnd.upperBound...]
        let authorityEnd = rest.firstIndex(where: { $0 == "/" || $0 == "?" || $0 == "#" }) ?? rest.endIndex
        let authority = rest[..<authorityEnd]
        let tail = rest[authorityEnd...]
        guard let at = authority.lastIndex(of: "@") else { return text }
        return "\(scheme)://\(authority[authority.index(after: at)...])\(tail)"
    }

    /// wowtype-sync 的最后一行：ok → (true, 其余)；error 说明 → (false, 说明)。
    static func result(_ output: String) -> (ok: Bool, message: String) {
        let lines = output.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        guard let last = lines.last else { return (false, "同步工具没有回话") }
        guard let space = last.firstIndex(of: " ") else {
            if last == "ok" { return (true, "") }
            if last == "error" { return (false, "同步工具报错") }
            return (false, last)
        }
        let word = String(last[..<space])
        let rest = String(last[last.index(after: space)...]).trimmingCharacters(in: .whitespaces)
        if word == "ok" { return (true, rest) }
        if word == "error" { return (false, rest.isEmpty ? "同步工具报错" : rest) }
        return (false, last)
    }

    /// 密码文件第一行去掉空白以后不是空的（和 core 的 load_pass 一样）。
    static func hasPassword(path: String) -> Bool {
        !TranslateKeyFile.read(path).isEmpty
    }

    // MARK: webdav.json

    static func readState(_ path: String) -> [String: Any] {
        guard let data = FileManager.default.contents(atPath: path),
              let object = try? JSONSerialization.jsonObject(with: data),
              let state = object as? [String: Any]
        else {
            return [:]
        }
        return state
    }

    /// 直接改 webdav.json 里的几个字段（保留给工具/旧调用；设置界面的开关现在走
    /// `webdav-set --auto-sync/--insecure-tls`，命令行会先拿本机同步锁）。
    /// 文件里没有秘密（秘密在 webdav.key/.pass）；已有文件读不懂时拒绝覆盖，免得把 ETag、基线弄丢。
    static func updateState(_ changes: [String: Any], path: String) throws {
        var state: [String: Any]
        if FileManager.default.fileExists(atPath: path) {
            guard let data = FileManager.default.contents(atPath: path),
                  let object = try? JSONSerialization.jsonObject(with: data),
                  let existing = object as? [String: Any]
            else {
                throw StateError.unreadable("\((path as NSString).lastPathComponent) 读不懂，先修好或删掉")
            }
            state = existing
        } else {
            state = freshState()
        }
        for (key, value) in changes { state[key] = value }
        if (state["device_id"] as? String ?? "").isEmpty {
            state["device_id"] = randomDeviceID()
        }
        guard let data = try? JSONSerialization.data(withJSONObject: state,
                                                      options: [.prettyPrinted, .sortedKeys]) else {
            throw StateError.writeFailed(path)
        }
        var bytes = data
        bytes.append(0x0A)
        let parent = (path as NSString).deletingLastPathComponent
        if !parent.isEmpty {
            try? FileManager.default.createDirectory(atPath: parent, withIntermediateDirectories: true,
                                                     attributes: [.posixPermissions: 0o700])
        }
        guard writePrivate(bytes, to: path) else { throw StateError.writeFailed(path) }
    }

    enum StateError: LocalizedError {
        case unreadable(String)
        case writeFailed(String)

        var errorDescription: String? {
            switch self {
            case .unreadable(let text): return text
            case .writeFailed(let path): return "\(path) 写不了"
            }
        }
    }

    private static func freshState() -> [String: Any] {
        [
            "version": 1,
            "url": "",
            "username": "",
            "device_id": randomDeviceID(),
            "device_name": "",
            "auto_sync": true,
            "period_hours": 12,
            "next_due_ms": 0,
            "last_attempt_ms": 0,
            "last_success_ms": 0,
            "failures": 0,
            "insecure_tls": false,
            "etags": [String: String](),
            "config_baseline": [String: Any](),
            "custom_baseline": [Any](),
        ]
    }

    private static func randomDeviceID() -> String {
        (0..<8).map { _ in String(format: "%02x", Int(UInt8.random(in: 0...255))) }.joined()
    }

    /// 整份原子写一个秘密文件（状态文件）：临时文件建出来就是 0600，写完再改名。
    private static func writePrivate(_ data: Data, to path: String) -> Bool {
        let tmp = path + ".tmp.\(getpid()).\(Int.random(in: 0..<1_000_000))"
        unlink(tmp)
        let fd = open(tmp, O_WRONLY | O_CREAT | O_TRUNC | O_EXCL, 0o600)
        guard fd >= 0 else { return false }
        fchmod(fd, 0o600)
        let written = data.withUnsafeBytes { writeAll(fd, $0.baseAddress, $0.count) }
        close(fd)
        guard written == data.count, rename(tmp, path) == 0 else {
            unlink(tmp)
            return false
        }
        return true
    }

    // MARK: 状态文字

    static func boolValue(_ value: Any?, default fallback: Bool) -> Bool {
        if let number = value as? NSNumber { return number.boolValue }
        if let bool = value as? Bool { return bool }
        return fallback
    }

    private static func intValue(_ value: Any?) -> Int {
        if let number = value as? NSNumber { return number.intValue }
        if let string = value as? String, let number = Int(string) { return number }
        return 0
    }

    /// 毫秒时间戳 → 本地时间；0/空 → 还没有。
    static func timeText(_ value: Any?) -> String {
        let milliseconds: Double
        if let number = value as? NSNumber {
            milliseconds = number.doubleValue
        } else if let string = value as? String, let number = Double(string) {
            milliseconds = number
        } else {
            return "还没有"
        }
        guard milliseconds > 0, milliseconds.isFinite else { return "还没有" }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .current
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: Date(timeIntervalSince1970: milliseconds / 1000))
    }

    /// 地址、用户名、密码文件、同步密钥都齐了（和 webdav-status 的 configured 一样）。
    static func isConfigured(_ state: [String: Any], passPath: String, keyPath: String) -> Bool {
        let url = (state["url"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let user = state["username"] as? String ?? ""
        return !url.isEmpty && !user.isEmpty && hasPassword(path: passPath)
            && FileManager.default.fileExists(atPath: keyPath)
    }

    /// webdav-status 的 JSON（或者直接读的 webdav.json）→ 一行给人看的状态。
    static func statusSummary(_ state: [String: Any], passPath: String, keyPath: String) -> String {
        let configured: Bool
        if let value = state["configured"] as? NSNumber {
            configured = value.boolValue
        } else if let value = state["configured"] as? Bool {
            configured = value
        } else {
            configured = isConfigured(state, passPath: passPath, keyPath: keyPath)
        }
        var parts = [configured
            ? "WebDAV 和同步密钥都已配置"
            : "还没有配置好：检查 WebDAV 地址、用户名、密码和同步密钥"]
        parts.append("上次同步：" + timeText(state["last_success_ms"]))
        if boolValue(state["auto_sync"], default: true) {
            let due = intValue(state["next_due_ms"])
            parts.append("下次自动同步：" + (due > 0 ? timeText(due) : "启动时"))
        } else {
            parts.append("自动同步关着")
        }
        let failures = intValue(state["failures"])
        if failures > 0 {
            parts.append("连续失败 \(failures) 次")
        }
        if let last = state["last"] as? [String: Any], !last.isEmpty {
            let names = ["dict_sync": "同步词库", "config_up": "上传配置",
                         "config_down": "下载配置", "compact": "整理云端数据"]
            let action = names[last["action"] as? String ?? ""] ?? "同步"
            if boolValue(last["ok"], default: true) == false,
               let error = last["error"] as? String, !error.isEmpty {
                parts.append("最近一次\(action)出错：\(error)")
            }
            if let warnings = last["warnings"] as? [Any], let first = warnings.first {
                parts.append("\(action)提示：\(first)")
            }
        }
        return parts.joined(separator: "；")
    }
}

/// POSIX 的 write（和 Swift 里各种 write 方法重名）。
private func writeAll(_ fd: Int32, _ buffer: UnsafeRawPointer?, _ count: Int) -> Int {
    #if canImport(Glibc)
    return Glibc.write(fd, buffer, count)
    #else
    return Darwin.write(fd, buffer, count)
    #endif
}