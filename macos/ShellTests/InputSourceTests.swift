// 只替换系统输入源查询和安装动作。沿用真实的控制器、配置和组字会话，不改测试机的输入法。
import AppKit

func runInputSourceTests() {
    testEnable()
    do { try testLaunchServices() } catch { check(false, "LaunchServices 测试准备失败", String(describing: error)) }
    let original = state.readInputSource
    defer { state.readInputSource = original }
    var source = Installer.CurrentSource.wowType
    state.readInputSource = { source }

    let (c, f) = session()
    func away(_ other: Installer.CurrentSource, milliseconds: Int) {
        c.deactivateServer(f) // IMK 先停用，系统随后换输入源；不发通知
        source = other
        RunLoop.main.run(until: Date(timeIntervalSinceNow: Double(milliseconds) / 1000))
        source = .wowType
        c.activateServer(f)
    }
    for ms in [7, 59, 350] {
        _ = c.externalMode("en")
        let generation = state.switchGeneration
        away(.abc, milliseconds: ms)
        check(c.externalMode("") == "zh" && state.switchGeneration == generation + 1,
              "切走 \(ms)ms 后回来，只应用一次 InitialMode")
    }
    _ = c.externalMode("en")
    let generation = state.switchGeneration
    for other in [Installer.CurrentSource.wowType, .secure, .unknown] {
        away(other, milliseconds: 60)
        check(c.externalMode("") == "en" && state.switchGeneration == generation,
              "\(other) 不重置会话模式")
    }
    source = .other
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.35))
    source = .wowType
    c.activateServer(f)
    check(state.switchGeneration == generation, "重新激活后，旧延迟检查不能影响下一次激活")

    let (last, client) = session(["InitialMode": "Last"])
    _ = last.externalMode("en")
    source = .other
    last.deactivateServer(client)
    source = .wowType
    last.activateServer(client)
    check(last.externalMode("") == "en" && state.switchGeneration == generation + 1,
          "停用时已切走也能识别，InitialMode=Last 仍保留英文")
}

private func testEnable() {
    typealias Status = Installer.SourceStatus
    let ready = Status(parent: true, mode: true, selectable: true, listed: true, selected: false)
    var status = Status(parent: false, mode: true, selectable: true, listed: true, selected: true)
    var actions = [String]()
    func enable(recover: Bool) -> Bool {
        Installer.ensureEnabled(read: { status }, open: { id in
            actions.append(id)
            if recover && id == Installer.bundleID && status.parent == false { status = ready }
            if recover && id == Installer.modeID && status.mode == false { status = ready }
        }, registerAgain: {
            actions.append("register")
            if recover { status = Status(parent: true, mode: false, selectable: false, listed: false, selected: false) }
        }, wait: {})
    }
    check(enable(recover: true) && actions == [Installer.bundleID], "子模式开、主输入法关时先启用主输入法")
    actions.removeAll()
    check(enable(recover: true) && actions.isEmpty, "已可用但未选中时无需重新启用")
    status = Status(parent: nil, mode: nil, selectable: false, listed: false, selected: false)
    check(enable(recover: true) && actions.suffix(2) == ["register", Installer.modeID], "登记缺失时重新登记并打开模式")
    for listed in [false, true] {
        actions.removeAll()
        status = Status(parent: true, mode: true, selectable: !listed, listed: listed, selected: true)
        check(!enable(recover: false) && actions.filter { $0 == "register" }.count == 1,
              "可用列表不一致时只重试一次，不能误报启用成功（AppKit=\(listed)）")
    }

    let selected = Status(parent: true, mode: true, selectable: true, listed: true, selected: true)
    var reads = 0
    check(!Installer.confirmSelection(read: {
        reads += 1
        return reads == 1 ? selected : ready
    }, wait: {}), "短暂选中又回退不能报告切换成功")
    check(Installer.confirmSelection(read: { selected }, wait: {}), "连续选中后确认切换")
}

// 在测试用的临时目录造最小应用包，只记录要传给 lsregister 的参数。
private func testLaunchServices() throws {
    let fm = FileManager.default
    let home = state.supportDir.appendingPathComponent("test-home").resolvingSymlinksInPath()
    func makeApp(_ path: String, id: String = Installer.bundleID) throws -> URL {
        let app = home.appendingPathComponent(path)
        let contents = app.appendingPathComponent("Contents")
        try fm.createDirectory(at: contents, withIntermediateDirectories: true)
        let plist = try PropertyListSerialization.data(fromPropertyList: ["CFBundleIdentifier": id],
                                                       format: .xml, options: 0)
        try plist.write(to: contents.appendingPathComponent("Info.plist"))
        return app
    }
    let installed = try makeApp("Library/Input Methods/WowType.app")
    let build = try makeApp("dist/WowType.app")
    let old = try makeApp("old build/WowType.app")
    let different = try makeApp("other/WowType.app", id: "org.example.other")
    let alias = home.appendingPathComponent("WowType.app")
    try fm.createSymbolicLink(at: alias, withDestinationURL: installed)
    let system = URL(fileURLWithPath: "/Library/Input Methods/WowType.app")
    let copies = [installed, alias, system, different, build, build, old]
    var calls = [String]()
    func refresh(_ target: URL) {
        Installer.refreshLaunchServices(installed: target, home: home, registered: copies) { flag, path in
            calls.append(flag + " " + path)
            if path == build.path { throw CocoaError(.fileReadUnknown) }
        }
    }
    refresh(build)
    check(calls.isEmpty, "开发目录里的程序不清理其他登记")
    refresh(installed)
    check(calls == ["-u " + build.path, "-u " + old.path, "-f " + installed.path],
          "只注销同 ID 副本，去重并保留正式安装，遇到失败继续刷新", "\(calls)")
    check(copies.filter { $0 != system }.allSatisfy { fm.fileExists(atPath: $0.path) },
          "清理 LaunchServices 不删除任何应用包")
    calls.removeAll()
    refresh(system)
    check(calls == ["-u " + build.path, "-u " + old.path, "-f " + system.resolvingSymlinksInPath().path],
          "系统级安装保留用户输入法及其符号链接", "\(calls)")
}
