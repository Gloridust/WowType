// 设置窗口「输入」页的「跨设备复制粘贴」一组用的状态：配对、取消配对、中转服务的访问口令和测试。
// 配对在这个进程（设置窗口）里做，结果写进配对文件；输入法那个进程盯着这个文件，自己跟上。
// 界面在 SettingsView.swift 的 SyncGroup。说明见 docs/SYNC.md。

import AppKit
import Darwin
import SwiftUI

final class SyncSettings: ObservableObject {
    /// 配对文件里记着的：配没配对、和谁配的
    @Published private(set) var paired = false
    @Published private(set) var devices: [String] = []
    /// 正在显示的配对码、「正在找另一台设备…」；没有是 nil
    @Published private(set) var note: String?
    /// 正在显示配对码（按钮变成「取消」）
    @Published private(set) var hosting = false
    /// 正在加入、正在测试中转服务
    @Published private(set) var busy = false
    @Published private(set) var tokenSet = false
    @Published private(set) var pingResult: String?

    private var pairing: SyncPairing?
    private var timer: Timer?
    private let statePath: String
    private let keyPath: String
    private let hostName: String

    init(state: AppState = .shared) {
        statePath = state.syncStatePath
        keyPath = state.syncRelayKeyPath
        hostName = state.syncHostName
        refresh()
    }

    deinit {
        timer?.invalidate()
    }

    /// ClipboardSyncDeviceName 留空时用的名字（输入框的占位文字）
    var defaultName: String { hostName }

    func refresh() {
        let state = SyncFiles.devices(stateFile: statePath)
        paired = state.paired
        devices = state.names
        tokenSet = !TranslateKeyFile.read(keyPath).isEmpty
    }

    /// 「配对」那一行的说明
    var summary: String {
        if let note { return note }
        if paired {
            return devices.isEmpty ? "已经配对" : "已经和 " + devices.joined(separator: "、") + " 配对"
        }
        return "还没有配对：在一台设备上显示配对码，在另一台上输入"
    }

    private func settings(_ config: WowtypeConfig) -> SyncPairSettings {
        SyncPairSettings(stateFile: statePath,
                         deviceName: config.clipboardSyncDeviceName.isEmpty ? hostName : config.clipboardSyncDeviceName,
                         lan: config.clipboardSyncLan, relayUrl: config.clipboardSyncRelayUrl, relayKeyFile: keyPath)
    }

    /// 「显示配对码」：等另一台设备输入。再点一次（「取消」）就停。
    func toggleCode(config: WowtypeConfig, toast: @escaping (String) -> Void) {
        if hosting {
            finish()
            return
        }
        guard pairing == nil, !busy else { return }
        hosting = true
        note = "正在准备配对码…"
        watch(SyncPairing(host: settings(config)), toast: toast)
    }

    /// 输入了另一台设备上显示的配对码。配上了返回 true 的回调里清空输入框。
    func join(code: String, config: WowtypeConfig, toast: @escaping (String) -> Void, done: @escaping () -> Void) {
        guard pairing == nil, !busy else { return }
        guard let code = SyncFiles.normalize(code: code) else {
            toast("配对码是 6 位数字")
            return
        }
        busy = true
        note = "正在找另一台设备…"
        watch(SyncPairing(join: settings(config), code: code), toast: toast, done: done)
    }

    private func watch(_ pairing: SyncPairing, toast: @escaping (String) -> Void, done: (() -> Void)? = nil) {
        self.pairing = pairing
        let timer = Timer(timeInterval: 0.2, repeats: true) { [weak self] _ in
            guard let self, let pairing = self.pairing else { return }
            switch pairing.state {
            case .starting:
                break
            case .waiting(let code):
                self.note = "配对码 \(SyncFiles.spaced(code))：在另一台设备的 WowType 设置里输入，5 分钟内有效"
            case .done(let device):
                self.finish()
                toast("已经和 \(device) 配对")
                done?()
            case .failed(let reason):
                self.finish()
                toast(reason)
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    /// 收尾：放掉这次配对（还在等的话就是取消），重新读配对文件。
    private func finish() {
        timer?.invalidate()
        timer = nil
        pairing = nil
        hosting = false
        busy = false
        note = nil
        refresh()
    }

    /// 取消配对：先问一句。只动这台设备。
    func unpair(toast: @escaping (String) -> Void) {
        let alert = NSAlert()
        alert.messageText = "取消配对？"
        alert.informativeText = "这台设备不再收到别的设备复制的内容，也不再把这里复制的发出去。"
            + "别的设备之间不受影响；以后想恢复，重新配一次对就行。"
        alert.addButton(withTitle: "取消配对")
        alert.addButton(withTitle: "不取消")
        guard alert.runModal() == .alertFirstButtonReturn else { return }
        toast(SyncFiles.unpair(stateFile: statePath) ? "已取消配对" : "配对文件改不了")
        refresh()
    }

    /// 存中转服务的访问口令（空串删掉）。单独一个只有自己能读的文件，不进 wowtype.conf。
    func setToken(_ token: String, toast: (String) -> Void) {
        if TranslateKeyFile.write(token, to: keyPath) {
            refresh()
            toast(tokenSet ? "访问口令已保存" : "访问口令已删除")
        } else {
            toast("访问口令没写进去：\(keyPath)")
        }
    }

    /// 测试中转服务：要连网，放后台线程。
    func ping(config: WowtypeConfig) {
        guard !busy else { return }
        let relay = config.clipboardSyncRelayUrl
        guard !relay.isEmpty else {
            pingResult = "先填中转服务的地址"
            return
        }
        busy = true
        pingResult = "正在连接…"
        let keyPath = self.keyPath
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let problem = SyncFiles.ping(relayUrl: relay, relayKeyFile: keyPath)
            DispatchQueue.main.async {
                guard let self else { return }
                self.busy = false
                self.pingResult = problem ?? "连得上，访问口令也对"
            }
        }
    }
}

/// 设置窗口「同步」页（WebDAV 数据同步）的状态：地址、用户名、密码、同步密钥、自动同步和
/// 词库/配置的按钮。字段和按钮照 Linux 的 settings/wowtype-config「同步」页；命令行参数和状态文件
/// 的读写在 macos/Sources/Shared/WebDavSync.swift。
///
/// 秘密不进命令行、也不进日志：密码用 0600 临时文件经 --pass-file 交给 CLI，输入密钥用 --import-file；
/// 只有用户点「显示」「复制」时才跑 webdav-key --show 把密钥读出来，不留在状态文字里。
final class WebDavSettings: ObservableObject {
    static let missingTool = "这个安装包里没有同步工具（wowtype-sync），更新 WowType 以后再试"

    /// WebDAV 地址、用户名：保存前只活在窗口里，点「保存」才写 webdav.json。
    @Published var url = ""
    @Published var user = ""
    /// 密码不读出来：留空表示沿用已经保存的那个。
    @Published var password = ""
    /// 「输入密钥」展开后的输入框。
    @Published var keyInput = ""
    @Published private(set) var insecureTLS = false
    @Published private(set) var autoSync = true
    @Published private(set) var busy = false
    @Published private(set) var status = ""
    @Published private(set) var keyShown = ""
    @Published private(set) var keySet = false
    @Published private(set) var passwordSet = false
    @Published private(set) var keyInputVisible = false

    /// 同步改了本机文件（custom.tsv / wowtype.conf）以后，让设置窗口重新读一遍。
    var onLocalDataChanged: (() -> Void)?
    /// 提示（设置窗口顶部的 toast）。
    var toast: ((String) -> Void)?

    private let statePath: String
    private let passPath: String
    private let keyPath: String
    private let dataDir: String
    private let configPath: String
    private var process: Process?
    private var refreshAfterBusy = false
    private var statusSeq = 0

    init(statePath: String, passPath: String, keyPath: String, dataDir: String, configPath: String) {
        self.statePath = statePath
        self.passPath = passPath
        self.keyPath = keyPath
        self.dataDir = dataDir
        self.configPath = configPath
        refresh()
    }

    deinit {
        process?.terminate()
    }

    var helperPath: String { WebDavSync.defaultHelperPath() }
    var helperAvailable: Bool { FileManager.default.isExecutableFile(atPath: helperPath) }
    /// 地址是 http:// 时密码会明文经过网络（同步的内容本身仍是加密的）。
    var httpWarning: Bool {
        url.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("http://")
    }

    /// 同步密钥那一行的副标题。
    var keySubtitle: String {
        if !keyShown.isEmpty { return keyShown }
        if keySet { return "已生成（•••• ••••，点「显示」查看，点「复制」复制）" }
        return "还没有同步密钥"
    }

    /// 按钮能不能点：有 helper、且没有命令正在跑。
    var controlsEnabled: Bool { helperAvailable && !busy }

    // MARK: 读状态

    /// 读 webdav.json（不包括秘密），刷新地址、用户名、开关和状态文字。
    func refresh() {
        let state = WebDavSync.readState(statePath)
        url = WebDavSync.publicURL(state["url"] as? String ?? "")
        user = state["username"] as? String ?? ""
        insecureTLS = WebDavSync.boolValue(state["insecure_tls"], default: false)
        autoSync = WebDavSync.boolValue(state["auto_sync"], default: true)
        passwordSet = WebDavSync.hasPassword(path: passPath)
        keySet = FileManager.default.fileExists(atPath: keyPath)
        status = helperAvailable
            ? WebDavSync.statusSummary(state, passPath: passPath, keyPath: keyPath)
            : Self.missingTool
    }

    /// 后台跑 webdav-status，刷新开关和状态行。
    func refreshStatus() {
        guard helperAvailable else {
            status = Self.missingTool
            return
        }
        guard !busy else {
            refreshAfterBusy = true
            return
        }
        statusSeq += 1
        let seq = statusSeq
        status = "正在读取同步状态…"
        let args = WebDavSync.command(action: "webdav-status",
                                      statePath: statePath, dataDir: dataDir, configPath: configPath)
        startProcess(args, timeout: 30) { [weak self] code, output in
            guard let self, seq == self.statusSeq else { return }
            if code == 0, let data = output.data(using: .utf8),
               let object = try? JSONSerialization.jsonObject(with: data),
               let state = object as? [String: Any] {
                self.autoSync = WebDavSync.boolValue(state["auto_sync"], default: self.autoSync)
                self.insecureTLS = WebDavSync.boolValue(state["insecure_tls"], default: self.insecureTLS)
                self.passwordSet = WebDavSync.hasPassword(path: self.passPath)
                self.keySet = FileManager.default.fileExists(atPath: self.keyPath)
                self.status = WebDavSync.statusSummary(state, passPath: self.passPath, keyPath: self.keyPath)
            } else {
                let (_, text) = WebDavSync.result(output)
                self.status = "读取同步状态失败：\(text)"
            }
        }
    }

    // MARK: 服务器设置

    /// 保存地址、用户名、密码（留空则沿用已保存的），顺带连一次。
    func save() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let cleanURL = url.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanUser = user.trimmingCharacters(in: .whitespacesAndNewlines)
        guard cleanURL.lowercased().hasPrefix("http://") || cleanURL.lowercased().hasPrefix("https://") else {
            showToast("WebDAV 地址要以 http:// 或 https:// 开头")
            return
        }
        guard WebDavSync.publicURL(cleanURL) == cleanURL else {
            showToast("地址里不要写用户名或密码，分开填在下面")
            return
        }
        guard !cleanUser.isEmpty else {
            showToast("先填 WebDAV 用户名")
            return
        }
        guard !password.contains("\n"), !password.contains("\r") else {
            showToast("密码不能含换行")
            return
        }
        guard password.isEmpty || password.contains(where: { !$0.isWhitespace }) else {
            showToast("先填 WebDAV 密码")
            return
        }
        var extra: [String] = []
        var cleanup: [String] = []
        if !password.isEmpty {
            // 密码只在 0600 临时文件里，不进 argv；命令跑完就删。原样写（不 trim），
            // 免得密码里合法的首尾空格被 TranslateKeyFile.write 去掉。
            guard let dir = makeTempDir(prefix: "wowtype-webdav-") else {
                showToast("临时密码文件写不了")
                return
            }
            let passFile = dir + "/webdav.pass"
            guard writePassword(password, to: passFile) else {
                removeTemp([dir])
                showToast("临时密码文件写不了")
                return
            }
            cleanup = [dir]
            extra = ["--pass-file", passFile]
        } else if !WebDavSync.hasPassword(path: passPath) {
            showToast("先填 WebDAV 密码")
            return
        }
        let args = WebDavSync.command(action: "webdav-set", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, url: cleanURL, user: cleanUser,
                                      insecure: insecureTLS, extra: extra)
        runSync(args, note: "正在保存并连接 WebDAV…", cleanup: cleanup, timeout: 180) { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.password = ""
                self.refresh()
                self.showToast("WebDAV 设置已保存，连接正常")
                return true
            }
            self.showToast("保存失败：\(text)")
            self.status = "保存失败：\(text)"
            return false
        }
    }

    /// 只测试已经保存的设置（不写文件）。
    func testConnection() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-test",
                                      statePath: statePath, dataDir: dataDir, configPath: configPath)
        runSync(args, note: "正在测试连接…", timeout: 180) { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.showToast("连接正常，认证也对")
                return true
            }
            // 失败时别让 refreshStatus 立刻把这一行覆盖掉（和 Linux 一样）。
            self.showToast("连接失败：\(text)")
            self.status = "连接失败：\(text)"
            return false
        }
    }

    // MARK: 开关（走 webdav-set，命令行会先拿本机锁）

    func setAutoSync(_ on: Bool) {
        guard !busy else {
            autoSync = !on
            return
        }
        guard helperAvailable else {
            // 没有同步工具就不可能有同步进程在跑，直接写状态文件是安全的（和以前一样）。
            do {
                try WebDavSync.updateState(["auto_sync": on], path: statePath)
                autoSync = on
                refreshStatus()
            } catch {
                autoSync = !on
                showToast("保存自动同步开关失败：\(error.localizedDescription)")
            }
            return
        }
        autoSync = on
        let args = WebDavSync.command(action: "webdav-set", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath,
                                      extra: ["--auto-sync", on ? "true" : "false"])
        runSync(args, note: on ? "正在打开自动同步…" : "正在关闭自动同步…", timeout: 180) {
            [weak self] ok, text in
            guard let self else { return false }
            if !ok {
                self.autoSync = !on
                self.showToast("保存自动同步开关失败：\(text)")
                return false
            }
            return true
        }
    }

    func setInsecureTLS(_ on: Bool) {
        guard !busy else {
            insecureTLS = !on
            return
        }
        guard helperAvailable else {
            do {
                try WebDavSync.updateState(["insecure_tls": on], path: statePath)
                insecureTLS = on
            } catch {
                insecureTLS = !on
                showToast("保存“接受自签名证书”失败：\(error.localizedDescription)")
            }
            return
        }
        insecureTLS = on
        let args = WebDavSync.command(action: "webdav-set", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath,
                                      extra: ["--insecure-tls", on ? "true" : "false"])
        runSync(args, note: on ? "正在打开接受自签名证书…" : "正在关闭接受自签名证书…", timeout: 180) {
            [weak self] ok, text in
            guard let self else { return false }
            if !ok {
                self.insecureTLS = !on
                self.showToast("保存“接受自签名证书”失败：\(text)")
                return false
            }
            return true
        }
    }

    // MARK: 同步密钥

    func toggleKey() {
        if !keyShown.isEmpty {
            keyShown = ""
            return
        }
        readKey { [weak self] key in self?.keyShown = key }
    }

    func copyKey() {
        if !keyShown.isEmpty {
            copyToPasteboard(keyShown)
            return
        }
        readKey { [weak self] key in self?.copyToPasteboard(key) }
    }

    private func readKey(_ done: @escaping (String) -> Void) {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        busy = true
        let args = WebDavSync.command(action: "webdav-key", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--show"])
        startProcess(args, timeout: 30) { [weak self] code, output in
            guard let self else { return }
            self.busy = false
            guard code == 0 else {
                let (_, text) = WebDavSync.result(output)
                self.showToast("读取同步密钥失败：\(text)")
                self.refreshStatusAfterBusy()
                return
            }
            let key = output.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !key.isEmpty else {
                self.showToast("读取同步密钥失败：同步工具没有回话")
                self.refreshStatusAfterBusy()
                return
            }
            self.keySet = true
            self.refreshStatusAfterBusy()
            done(key)
        }
    }

    /// 生成新密钥（界面先确认过）。
    func generateKey() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-key", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--generate"])
        runSync(args, note: "正在生成新密钥…", timeout: 180) { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.keyShown = ""
                self.keySet = true
                self.refresh()
                self.showToast("已生成新密钥；其他设备要输入新密钥才能继续同步")
                return true
            }
            self.showToast("生成新密钥失败：\(text)")
            self.status = "生成新密钥失败：\(text)"
            return false
        }
    }

    func toggleKeyInput() {
        keyInputVisible.toggle()
        if !keyInputVisible { keyInput = "" }
    }

    /// 导入另一台设备上的同步密钥（界面先点「输入密钥」填好）。
    func importKey() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let key = keyInput.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else {
            showToast("先粘贴同步密钥")
            return
        }
        guard let dir = makeTempDir(prefix: "wowtype-key-") else {
            showToast("临时密钥文件写不了")
            return
        }
        let keyFile = dir + "/webdav.key"
        guard TranslateKeyFile.write(key, to: keyFile) else {
            removeTemp([dir])
            showToast("临时密钥文件写不了")
            return
        }
        let args = WebDavSync.command(action: "webdav-key", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--import-file", keyFile])
        runSync(args, note: "正在导入同步密钥…", cleanup: [dir], timeout: 180) { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.keyInput = ""
                self.keyInputVisible = false
                self.keyShown = ""
                self.keySet = true
                self.showToast("已输入同步密钥")
                return true
            }
            self.showToast("输入密钥失败：\(text)")
            self.status = "输入密钥失败：\(text)"
            return false
        }
    }

    // MARK: 词库与配置

    /// 「同步词库」：双向合并，不删另一台设备独有的词。跑完提示重启输入法。
    func syncDict() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-dict-sync", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--force"])
        runSync(args, note: "正在同步词库…") { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.onLocalDataChanged?()
                self.showToast("词库同步完成，重启输入法后生效")
            } else {
                self.showToast("同步失败：\(text)")
            }
            return true
        }
    }

    /// 「整理云端数据」（界面先确认过）。
    func compact() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-compact", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--category", "all"])
        runSync(args, note: "正在整理云端数据…") { [weak self] ok, text in
            guard let self else { return false }
            self.showToast(ok ? "云端数据已整理，重启输入法后生效" : "整理失败：\(text)")
            return true
        }
    }

    func uploadConfig() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-config-up",
                                      statePath: statePath, dataDir: dataDir, configPath: configPath)
        runSync(args, note: "正在上传配置…") { [weak self] ok, text in
            self?.showToast(ok ? "配置已上传" : "上传失败：\(text)")
            return true
        }
    }

    /// 「下载配置」（界面先确认过）：下载会覆盖本机配置，成功后刷新窗口里的控件。
    func downloadConfig() {
        guard !busy else { return }
        guard helperAvailable else {
            showToast(Self.missingTool)
            return
        }
        let args = WebDavSync.command(action: "webdav-config-down", statePath: statePath, dataDir: dataDir,
                                      configPath: configPath, extra: ["--force"])
        runSync(args, note: "正在下载配置…") { [weak self] ok, text in
            guard let self else { return false }
            if ok {
                self.refresh()
                self.onLocalDataChanged?()
                self.showToast("配置已下载，重启输入法后生效")
            } else {
                self.showToast("下载失败：\(text)")
            }
            return true
        }
    }

    /// 设置窗口退出时：别把还在跑的命令留在后台（它可能还在改 webdav.json）。
    func stop() {
        process?.terminate()
        process = nil
    }

    // MARK: 跑命令行

    /// 跑一条 wowtype-sync；跑完在主线程调 done(成没成, 说明)。done 返回 false 表示“别刷新状态”。
    ///
    /// 同步给足够长的预算（每次 WebDAV 请求最坏 60 秒 × 重试，一次要下多份快照）；超时被杀
    /// 以后本地文件可能已经装了一半，必须重新读窗口里的数据。
    private func runSync(_ args: [String], note: String, cleanup: [String] = [],
                         timeout: TimeInterval = 1800,
                         done: @escaping (Bool, String) -> Bool) {
        guard !busy else {
            removeTemp(cleanup)
            return
        }
        guard helperAvailable else {
            removeTemp(cleanup)
            showToast(Self.missingTool)
            return
        }
        busy = true
        status = note
        startProcess(args, timeout: timeout) { [weak self] code, output in
            guard let self else { return }
            self.busy = false
            self.removeTemp(cleanup)
            if code == -2 {
                // 超时被杀：CLI 可能已经安装了一部分（词库/配置），把窗口对齐到磁盘。
                self.refresh()
                self.onLocalDataChanged?()
            }
            let (ok, text) = WebDavSync.result(output)
            let keep = done(ok, text)
            if self.refreshAfterBusy {
                self.refreshAfterBusy = false
                self.refreshStatus()
            } else if keep {
                self.refreshStatus()
            }
        }
    }

    /// 后台起一条命令（网络、磁盘都在子进程里，不占主线程）。超时以后 terminate。
    private func startProcess(_ args: [String], timeout: TimeInterval,
                              completion: @escaping (Int32, String) -> Void) {
        guard let executable = args.first, !executable.isEmpty else {
            completion(-1, "同步工具没有路径")
            return
        }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executable)
        process.arguments = Array(args.dropFirst())
        process.standardInput = FileHandle.nullDevice
        let pipe = Pipe()
        process.standardOutput = pipe
        process.standardError = pipe

        let lock = NSLock()
        var timedOut = false
        let timer = DispatchWorkItem {
            lock.lock()
            timedOut = true
            lock.unlock()
            if process.isRunning { process.terminate() }
        }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + timeout, execute: timer)

        self.process = process
        do {
            try process.run()
        } catch {
            timer.cancel()
            self.process = nil
            DispatchQueue.main.async {
                completion(-1, "同步工具起不来：\(error.localizedDescription)")
            }
            return
        }
        DispatchQueue.global(qos: .userInitiated).async {
            process.waitUntilExit()
            timer.cancel()
            let data = pipe.fileHandleForReading.readDataToEndOfFile()
            let output = String(decoding: data, as: UTF8.self)
            lock.lock()
            let expired = timedOut
            lock.unlock()
            DispatchQueue.main.async {
                if self.process === process { self.process = nil }
                completion(expired ? -2 : process.terminationStatus, expired ? "等太久了，没有结果" : output)
            }
        }
    }

    private func refreshStatusAfterBusy() {
        if refreshAfterBusy {
            refreshAfterBusy = false
            refreshStatus()
        }
    }

    private func copyToPasteboard(_ key: String) {
        guard !key.isEmpty else { return }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        guard pasteboard.setString(key, forType: .string) else {
            showToast("剪贴板用不了，可以点「显示」自己抄下来")
            return
        }
        showToast("同步密钥已复制")
    }

    // MARK: 临时秘密文件（0600）

    /// 密码原样写进临时文件（只在末尾补一个换行）。不用 TranslateKeyFile.write：它会 trim，
    /// 密码里合法的首尾空白会被悄悄去掉。文件建出来就是 0600。
    private func writePassword(_ password: String, to path: String) -> Bool {
        unlink(path)
        let fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_EXCL, 0o600)
        guard fd >= 0 else { return false }
        fchmod(fd, 0o600)
        let bytes = Array((password + "\n").utf8)
        let written = bytes.withUnsafeBytes { Darwin.write(fd, $0.baseAddress, $0.count) }
        close(fd)
        return written == bytes.count
    }

    private func makeTempDir(prefix: String) -> String? {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("\(prefix)\(UUID().uuidString)").path
        do {
            try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true,
                                                    attributes: [.posixPermissions: 0o700])
            return dir
        } catch {
            return nil
        }
    }

    private func removeTemp(_ paths: [String]) {
        for path in paths {
            try? FileManager.default.removeItem(atPath: path)
        }
    }

    private func showToast(_ text: String) {
        toast?(text)
    }
}
