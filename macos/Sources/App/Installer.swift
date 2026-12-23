// 向系统登记输入法（install.sh 装好以后调用）。和 Squirrel 的做法一样：
// TISRegisterInputSource 登记安装包，TISEnableInputSource 打开，TISSelectInputSource 切过去。
// 卸载（--uninstall、设置窗口「帮助」→「卸载 WowType」）也在这里。

import AppKit
import Carbon
import Foundation

enum Installer {
    static let bundleID = Bundle.main.bundleIdentifier ?? "io.github.gloridust.inputmethod.WowType"
    static var modeID: String { bundleID + ".Hans" }

    // 只在安装脚本显式要求时清理。日常启动、手动登记、--enable 的重试都不动其他副本。
    static func register(cleanup: Bool = false) -> Bool {
        if cleanup {
            let copies = NSWorkspace.shared.urlsForApplications(withBundleIdentifier: bundleID)
            refreshLaunchServices(installed: Bundle.main.bundleURL, home: FileManager.default.homeDirectoryForCurrentUser,
                                  registered: copies) { flag, path in
                try LocalModelInstaller.run(lsregister, [flag, path], timeout: 3)
            }
        }
        let status = TISRegisterInputSource(Bundle.main.bundleURL as CFURL)
        print(status == noErr ? "已登记 \(Bundle.main.bundleURL.path)" : "登记失败（\(status)）")
        return status == noErr
    }

    /// 只撤销当前用户构建、解压的同名同 ID 副本的登记，不删除文件。
    /// 不处理其他用户、系统安装、外置卷或指向正式安装的符号链接。
    static func refreshLaunchServices(installed: URL, home: URL, registered: [URL],
                                      run: (String, String) throws -> Void) {
        let fm = FileManager.default
        let app = installed.resolvingSymlinksInPath()
        let userApp = home.appendingPathComponent("Library/Input Methods/WowType.app")
        let systemApp = URL(fileURLWithPath: "/Library/Input Methods/WowType.app")
        guard [userApp, systemApp].contains(where: { $0.resolvingSymlinksInPath().path == app.path }) else { return }

        let roots = [home, fm.temporaryDirectory, URL(fileURLWithPath: "/tmp")]
            .map { $0.resolvingSymlinksInPath().path + "/" }
        var seen = Set<String>()
        var failures = 0
        let deadline = ProcessInfo.processInfo.systemUptime + 5
        for url in registered where url.isFileURL {
            let copy = url.resolvingSymlinksInPath()
            guard copy.path != app.path, copy.lastPathComponent == "WowType.app",
                  copy.deletingLastPathComponent().lastPathComponent != "Input Methods",
                  roots.contains(where: { copy.path.hasPrefix($0) }),
                  seen.insert(copy.path).inserted,
                  let attrs = try? fm.attributesOfItem(atPath: copy.path),
                  (attrs[.ownerAccountID] as? NSNumber)?.uint32Value == geteuid(),
                  Bundle(url: copy)?.bundleIdentifier == bundleID else { continue }
            if ProcessInfo.processInfo.systemUptime >= deadline {
                NSLog("WowType: 清理 LaunchServices 登记超时，跳过剩余副本")
                break
            }
            do { try run("-u", copy.path) } catch { failures += 1 }
        }
        // 即使个别副本注销失败，也刷新正式版本，随后照常调用 TISRegisterInputSource。
        do { try run("-f", app.path) } catch { failures += 1 }
        if failures > 0 { NSLog("WowType: LaunchServices 有 %d 项操作失败，继续登记输入法", failures) }
    }

    /// 这个安装包登记过的输入源（includeAllInstalled：没打开的也要列出来）。
    private static func sources(all: Bool = true) -> [TISInputSource] {
        let filter = [kTISPropertyBundleID as String: bundleID] as CFDictionary
        guard let list = TISCreateInputSourceList(filter, all)?.takeRetainedValue() as? [TISInputSource] else {
            return []
        }
        return list
    }

    private static func string(_ source: TISInputSource, _ key: CFString) -> String? {
        guard let raw = TISGetInputSourceProperty(source, key) else { return nil }
        return Unmanaged<CFString>.fromOpaque(raw).takeUnretainedValue() as String
    }

    private static func bool(_ source: TISInputSource, _ key: CFString) -> Bool {
        guard let raw = TISGetInputSourceProperty(source, key) else { return false }
        return CFBooleanGetValue(Unmanaged<CFBoolean>.fromOpaque(raw).takeUnretainedValue())
    }

    private static func source(_ id: String, all: Bool = true) -> TISInputSource? {
        sources(all: all).first { string($0, kTISPropertyInputSourceID) == id }
    }

    // 子模式的 enabled 位在主输入法关闭后也可能为真。另查只列已启用项的 TIS 列表和
    // AppKit 输入框能用的列表，不能仅凭 TISEnableInputSource 返回 noErr 就报告成功。
    struct SourceStatus {
        let parent: Bool?
        let mode: Bool?
        let selectable: Bool
        let listed: Bool
        let selected: Bool

        var ready: Bool { parent == true && mode == true && selectable && listed }

        var summary: String {
            func label(_ enabled: Bool?) -> String {
                guard let enabled else { return "未登记" }
                return enabled ? "已打开" : "没打开"
            }
            return "主输入法\(label(parent))，简体模式\(label(mode))，"
                + "TIS 可选=\(selectable)，输入框可用=\(listed)，当前选中=\(selected)"
        }
    }

    static func status() -> SourceStatus {
        let installed = sources()
        func enabled(_ id: String) -> Bool? {
            installed.first { string($0, kTISPropertyInputSourceID) == id }
                .map { bool($0, kTISPropertyInputSourceIsEnabled) }
        }
        let selectable = source(modeID, all: false).map { bool($0, kTISPropertyInputSourceIsSelectCapable) } ?? false
        // 不激活这个输入框，不改变前台应用或当前输入源。
        let view = NSTextView(frame: .zero)
        let context = NSTextInputContext(client: view)
        return SourceStatus(parent: enabled(bundleID), mode: enabled(modeID), selectable: selectable,
                            listed: context.keyboardInputSources?.contains(modeID) == true,
                            selected: currentSource() == .wowType && context.selectedKeyboardInputSource == modeID)
    }

    // 只在安装命令中等待系统更新登记，输入法运行时不会走这里。每次都重新取对象，
    // 登记前的 TISInputSource 可能仍保留旧状态。
    static func ensureEnabled(read: () -> SourceStatus, open: (String) -> Void,
                              registerAgain: () -> Void, wait: () -> Void) -> Bool {
        func attempt() -> Bool {
            let before = read()
            if before.ready { return true }
            guard before.parent != nil else { return false }
            // 主项关闭，或两项都开但可用列表缺失时，从主项开始刷新。
            if before.parent == false || before.mode == true {
                open(bundleID)
                wait()
            }
            let after = read()
            if after.ready { return true }
            if after.mode != nil { open(modeID) }
            for _ in 0..<5 {
                wait()
                if read().ready { return true }
            }
            return false
        }
        if attempt() { return true }
        registerAgain()
        wait()
        return attempt()
    }

    // 系统可能短暂激活后立即回退，连续两次都在可用列表中且被选中才确认。
    static func confirmSelection(read: () -> SourceStatus, wait: () -> Void) -> Bool {
        var previous = false
        for _ in 0..<5 {
            wait()
            let current = read()
            let selected = current.ready && current.selected
            if previous && selected { return true }
            previous = selected
        }
        return false
    }

    private static func waitForUpdate() {
        RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.1))
    }

    static func enable() -> Bool {
        _ = NSApplication.shared
        let ok = ensureEnabled(read: status, open: { id in
            guard let item = source(id) else { return }
            let result = TISEnableInputSource(item)
            if result != noErr { print("打开 \(id) 失败（\(result)）") }
        }, registerAgain: { _ = register() }, wait: waitForUpdate)
        print(ok ? "已打开 \(modeID)" : "打开失败：\(sourceSummary)")
        return ok
    }

    static func select() -> Bool {
        _ = NSApplication.shared
        guard status().ready, let item = source(modeID, all: false) else {
            print("输入源不可用，请先 --enable：\(sourceSummary)")
            return false
        }
        let result = TISSelectInputSource(item)
        guard result == noErr else {
            print("切换失败（\(result)）")
            return false
        }
        if confirmSelection(read: status, wait: waitForUpdate) {
            print("系统当前输入源为 WowType")
            return true
        }
        print("未确认切换：\(sourceSummary)")
        return false
    }

    static func disable() -> Bool {
        var ok = true
        for source in sources() where bool(source, kTISPropertyInputSourceIsEnabled) {
            ok = TISDisableInputSource(source) == noErr && ok
        }
        print(ok ? "已关闭" : "关闭失败")
        return ok
    }

    // 只记录类别，不记录应用、窗口或输入内容。安全输入时不把临时英文键盘算成切走。
    enum CurrentSource: String {
        case wowType, abc, other, unknown, secure

        var switchedAway: Bool { self == .abc || self == .other }
    }

    static func currentSource() -> CurrentSource {
        if IsSecureEventInputEnabled() { return .secure }
        guard let source = TISCopyCurrentKeyboardInputSource()?.takeRetainedValue() else { return .unknown }
        let id = string(source, kTISPropertyInputSourceID)
        if id == "com.apple.keylayout.ABC" { return .abc }
        let bundle = string(source, kTISPropertyBundleID)
        if bundle == bundleID || id == modeID || id == bundleID { return .wowType }
        return id == nil && bundle == nil ? .unknown : .other
    }

    /// 诊断信息用：系统里登记了没有、打开了没有、是不是正在用（在主线程上调）
    static var sourceSummary: String { status().summary }

    // MARK: 卸载

    /// 和 lsregister -u 一样从 LaunchServices 去掉这个程序的登记
    private static let lsregister = "/System/Library/Frameworks/CoreServices.framework/Frameworks/"
        + "LaunchServices.framework/Support/lsregister"

    /// 装好的 WowType.app：现在跑的这个（在「Input Methods」目录里才算，构建目录里的不删），
    /// 和 ~/Library/Input Methods 里的那个
    static func installedApps() -> [URL] {
        var apps: [URL] = []
        let me = Bundle.main.bundleURL.standardizedFileURL
        if me.lastPathComponent == "WowType.app", me.deletingLastPathComponent().lastPathComponent == "Input Methods" {
            apps.append(me)
        }
        let user = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Input Methods/WowType.app")
            .standardizedFileURL
        if FileManager.default.fileExists(atPath: user.path), !apps.contains(user) {
            apps.append(user)
        }
        return apps
    }

    /// 卸载：关掉输入源、停掉别的 WowType 进程（输入法收到 SIGTERM 会先存学习数据）、从 LaunchServices
    /// 去掉登记、删掉程序。用户数据（~/Library/Application Support/WowType）不动。返回 (都做到了, 给人看的说明)。
    static func uninstall(supportDir: URL) -> (ok: Bool, message: String) {
        let apps = installedApps()
        guard !apps.isEmpty else {
            return (false, "没找到装好的 WowType.app（~/Library/Input Methods 里没有）")
        }
        _ = disable()
        // 别的 WowType 进程：输入法（系统按需启动）、另一个设置窗口
        let me = ProcessInfo.processInfo.processIdentifier
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: bundleID)
            .filter { $0.processIdentifier != me && !$0.isTerminated }
        for app in others {
            kill(app.processIdentifier, SIGTERM)
        }
        let deadline = Date().addingTimeInterval(3)
        while others.contains(where: { !$0.isTerminated }) && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        for app in others where !app.isTerminated {
            app.forceTerminate()
        }
        var problems: [String] = []
        for app in apps {
            _ = try? LocalModelInstaller.run(lsregister, ["-u", app.path], timeout: 30)
            do {
                try FileManager.default.removeItem(at: app)
            } catch {
                problems.append("删不掉 \((app.path as NSString).abbreviatingWithTildeInPath)：\(error.localizedDescription)")
            }
        }
        // 菜单栏的输入法菜单会缓存输入法列表和图标，重启一下它（系统会马上把它拉起来）
        _ = try? LocalModelInstaller.run("/usr/bin/killall", ["TextInputMenuAgent"], timeout: 10)
        let data = (supportDir.path as NSString).abbreviatingWithTildeInPath
        if !problems.isEmpty {
            return (false, problems.joined(separator: "\n") + "\n可以在访达里手动删掉。用户数据还在 \(data)。")
        }
        return (true, "已卸载 WowType。自定义词、学到的词和设置还在 \(data)，不要了可以手动删掉。"
                + "输入法列表里还看得到 WowType 的话，注销重新登录一次就没了。")
    }
}
