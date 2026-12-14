// 开发者模式的打字记录（docs/DEVLOG.md）：默认关（wowtype.conf 的 DeveloperMode）。开着时核心把每次上屏
// 明文记进数据目录的 devlog.jsonl（打的原始输入、光标前的上文、当时的候选、选了第几个），只有输入法写；
// 设置窗口只看条数和大小、导出、清空。和 Linux 设置界面的 devlog_summary / export_devlog / clear_devlog 一样。
// 这里不依赖 AppKit，Linux 上的按键测试也能编译。
import Foundation
import CWowtype
#if canImport(Glibc)
import Glibc
#else
import Darwin
#endif

public enum DevLog {
    public static let fileName = "devlog.jsonl"

    /// 打开开关前要用户确认的话（三端一样，Linux 是 DEVLOG_WARNING）。
    public static let warning = """
        打开以后，WowType 会把你打的字明文记在这台电脑上：每次上屏的拼音、光标前的几个字、当时的候选、选了第几个，还有在哪个应用里打的。

        密码框里的不记；但终端里的密码提示这类没有标成密码框的地方，在中文模式下打的密码会被记下来。

        记录只存在本机，不上传，「复制诊断信息」也不带它。调试完请关掉，并清空记录。
        """

    public static let info = "调排序用：记下每次上屏打的拼音、当时的候选和选了第几个，放弃的、上屏后马上退格的也记。"
        + "用 tools/devlog.py 看汇总、转成评测用例。默认关，记录是明文的。"

    /// 按设置打开或关上（输入法进程里调；整个进程一份）。
    public static func apply(enabled: Bool, path: String) {
        if enabled {
            _ = wowtype_devlog_configure(path, 1)
        } else {
            _ = wowtype_devlog_configure(nil, 0)
        }
    }

    /// 现在在哪个应用里打字（bundle id），记在每条记录里。
    public static func setApp(_ name: String) {
        wowtype_devlog_set_app(name)
    }

    // 用 lstat 区分不存在、不可访问和悬空符号链接，避免静默丢掉一份记录。
    private static func existingFiles(_ path: String) throws -> [String] {
        var result: [String] = []
        for file in [path + ".1", path] {
            var info = stat()
            if lstat(file, &info) == 0 {
                result.append(file)
            } else if errno != ENOENT {
                throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
            }
        }
        return result
    }

    /// 记录文件，旧的在前（换下来的 .1、现在的）；只列存在的目录项。
    public static func files(_ path: String) -> [String] {
        (try? existingFiles(path)) ?? []
    }

    /// 有多少条（一行一条）、一共多大。
    public static func summary(_ path: String) -> (count: Int, bytes: Int) {
        summaryWithCompleteness(path).result
    }

    private static func readLog(_ path: String, into output: FileHandle? = nil) throws -> (count: Int, bytes: Int) {
        // 文件可能在枚举后被替换。在已打开的描述符上检查类型，避免等待 FIFO 写端。
        let fd = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
        defer { _ = close(fd) }
        var info = stat()
        guard fstat(fd, &info) == 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
        guard info.st_mode & mode_t(S_IFMT) == mode_t(S_IFREG) else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(EINVAL))
        }

        let input = FileHandle(fileDescriptor: fd, closeOnDealloc: false)
        // 读取打开时已有的字节。持续写入新日志不会延长本次请求。
        var remaining = info.st_size
        var count = 0
        var bytes = 0
        while remaining > 0 {
            guard let data = try input.read(upToCount: Int(min(remaining, 64 * 1024))), !data.isEmpty else {
                throw NSError(domain: NSPOSIXErrorDomain, code: Int(EIO))
            }
            try output?.write(contentsOf: data)
            remaining -= off_t(data.count)
            bytes += data.count
            count += data.reduce(0) { $1 == 0x0a ? $0 + 1 : $0 }
        }
        return (count, bytes)
    }

    private static func summaryWithCompleteness(_ path: String) -> (result: (count: Int, bytes: Int), complete: Bool) {
        var count = 0
        var bytes = 0
        var complete = true
        guard let sources = try? existingFiles(path) else { return ((0, 0), false) }
        for file in sources {
            guard let result = try? readLog(file) else {
                complete = false
                continue
            }
            bytes += result.bytes
            count += result.count
        }
        return ((count, bytes), complete)
    }

    /// 文件未变化时复用统计；读取期间文件变化则不缓存结果。
    public struct SummaryCache: Sendable {
        private struct Signature: Equatable, Sendable {
            let path: String
            let size: UInt64
            let modified: Date
            let inode: UInt64
        }
        private var signatures: [Signature]?
        private var cachedPath: String?
        private var cached = (count: 0, bytes: 0)

        public init() {}

        private func signature(_ path: String) -> [Signature]? {
            var result: [Signature] = []
            guard let sources = try? DevLog.existingFiles(path) else { return nil }
            for file in sources {
                let targetPath = URL(fileURLWithPath: file).resolvingSymlinksInPath().path
                guard let attrs = try? FileManager.default.attributesOfItem(atPath: targetPath),
                      attrs[.type] as? FileAttributeType == .typeRegular,
                      let size = attrs[.size] as? NSNumber,
                      let modified = attrs[.modificationDate] as? Date,
                      let inode = attrs[.systemFileNumber] as? NSNumber else { return nil }
                result.append(Signature(path: targetPath,
                                       size: size.uint64Value,
                                       modified: modified,
                                       inode: inode.uint64Value))
            }
            return result
        }

        public mutating func summary(_ path: String) -> (count: Int, bytes: Int) {
            summaryWithStatus(path).result
        }

        public mutating func summaryWithStatus(_ path: String) -> (result: (count: Int, bytes: Int), complete: Bool) {
            let before = signature(path)
            if let before, cachedPath == path, before == signatures { return (cached, true) }
            let (result, complete) = DevLog.summaryWithCompleteness(path)
            let after = signature(path)
            if complete, let before, let after, before == after {
                signatures = after
                cachedPath = path
                cached = result
            } else {
                signatures = nil
                cachedPath = nil
            }
            return (result, complete)
        }
    }

    public struct SummarySnapshot: Sendable {
        public let count: Int
        public let bytes: Int
        public let hasFiles: Bool
        public let complete: Bool
    }

    /// 统计、清空和导出在非主 actor 中串行执行。
    public actor LogAccess {
        private var cache = SummaryCache()

        // 跨 actor 调用会离开主线程；在更新缓存期间不挂起，避免旧读取后返回覆盖新缓存。
        public func read(_ path: String) -> SummarySnapshot {
            let (summary, complete) = cache.summaryWithStatus(path)
            return SummarySnapshot(count: summary.count, bytes: summary.bytes,
                                   hasFiles: !DevLog.files(path).isEmpty,
                                   complete: complete)
        }

        public func clear(_ path: String) -> Bool {
            let cleared = DevLog.clear(path: path)
            cache = SummaryCache()
            return cleared
        }

        public func export(from path: String, to dest: String) throws -> Int {
            try DevLog.export(from: path, to: dest)
        }
    }

    /// 清空：删掉记录和换下来的旧文件（核心的 devlog::clear）。输入法开着关着都行。
    public static func clear(path: String) -> Bool {
        wowtype_devlog_clear(path) == 0
    }

    private enum ExportError: LocalizedError {
        case logDestination

        var errorDescription: String? {
            "请选择其他文件名或保存位置。导出文件不能与打字记录共用位置。"
        }
    }

    /// 把记录（旧的在前）合成一个文件存到 dest，只有自己能读。返回条数。
    @discardableResult
    public static func export(from path: String, to dest: String) throws -> Int {
        let sources = try existingFiles(path)
        let destination = URL(fileURLWithPath: dest)
        let directory = destination.deletingLastPathComponent()
        let log = URL(fileURLWithPath: path)
        let logDirectory = log.deletingLastPathComponent()
        let logName = log.lastPathComponent

        func checkDestination() throws {
            let name = destination.lastPathComponent
            if name.caseInsensitiveCompare(logName) == .orderedSame
                || name.caseInsensitiveCompare(logName + ".1") == .orderedSame {
                // 轮转前 .1 可能不存在，不能仅通过目标文件的 inode 判断。
                var originalDirectory = stat()
                var targetDirectory = stat()
                if stat(logDirectory.path, &originalDirectory) == 0,
                   stat(directory.path, &targetDirectory) == 0,
                   originalDirectory.st_dev == targetDirectory.st_dev,
                   originalDirectory.st_ino == targetDirectory.st_ino {
                    throw ExportError.logDestination
                }
            }
            var targetInfo = stat()
            guard stat(dest, &targetInfo) == 0 else { return }
            for file in [path, path + ".1"] {
                var sourceInfo = stat()
                if stat(file, &sourceInfo) == 0 && sourceInfo.st_dev == targetInfo.st_dev
                    && sourceInfo.st_ino == targetInfo.st_ino {
                    throw ExportError.logDestination
                }
            }
        }
        try checkDestination()
        var template = Array(directory.appendingPathComponent(".wowtype-devlog-XXXXXX").path.utf8CString)
        return try template.withUnsafeMutableBufferPointer { buffer in
            guard let name = buffer.baseAddress else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(EINVAL)) }
            let fd = mkstemp(name)
            guard fd >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
            var open = true
            var published = false
            defer {
                if open { _ = close(fd) }
                if !published { _ = unlink(name) }
            }
            guard fchmod(fd, 0o600) == 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
            let output = FileHandle(fileDescriptor: fd, closeOnDealloc: false)
            var count = 0
            for file in sources {
                count += try readLog(file, into: output).count
            }
            open = false
            guard close(fd) == 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
            try checkDestination()
            guard dest.withCString({ rename(name, $0) }) == 0 else {
                throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
            }
            published = true
            return count
        }
    }

    public static func sizeText(_ bytes: Int) -> String {
        bytes >= 1_000_000
            ? String(format: "%.1f MB", Double(bytes) / 1e6)
            : String(format: "%.1f KB", max(Double(bytes) / 1e3, 0.1))
    }

    /// 「打字记录」那一行的副标题。
    public static func statusText(path: String, enabled: Bool) -> String {
        statusText(summary: summary(path), enabled: enabled)
    }

    public static func statusText(summary: (count: Int, bytes: Int), enabled: Bool) -> String {
        let (count, bytes) = summary
        if count > 0 {
            return "\(count) 条，\(sizeText(bytes))" + (enabled ? "" : "（开发者模式关着，不再记新的）")
        }
        return enabled ? "还没有记录" : "开发者模式关着，什么都不记"
    }
}
