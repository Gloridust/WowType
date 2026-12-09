# 跨设备复制粘贴

一台电脑上复制的文字，在另一台装了 WowType 的电脑上直接粘贴。类似微信输入法的「跨设备粘贴」，
不同的是没有账号、不经过 WowType 的服务器，内容端到端加密。

Linux（fcitx5）、macOS、Windows 三端都有，可以互相配对（见[各端的情况](#各端的情况)）。

## 怎么用

1. 两台设备都打开 WowType 设置 →「输入」→「跨设备复制粘贴」（Windows 在「跨设备」页，改完要点「保存」）。
2. 在一台上点「显示配对码」，在另一台上输入这 6 位数字。配对码 5 分钟内有效，输错 5 次作废。
3. 配好以后，一台上复制的文字，在另一台上按 `Ctrl+V`（macOS 是 `Command+V`），或者打 `v` 再按空格，在「剪贴板」里选。

第三台设备找已经配好对的任何一台再配一次就行。

只传文字，一条最多 16 KB。图片和文件不传，见[为什么不传文件](#为什么不传文件)。

## 两条路

| | 局域网直连 | 自建中转服务 |
|---|---|---|
| 什么时候用得上 | 两台设备在同一个局域网 | 不在同一个局域网（公司和家里） |
| 要准备什么 | 防火墙放行 39217 的 UDP 和 TCP | 自己部署一个 Cloudflare Worker，见 [relay/cloudflare](../relay/cloudflare/README.md) |
| 经过谁 | 不经过任何服务器 | 你自己的 Worker，它只看得到密文 |
| 设置项 | `ClipboardSyncLan`（默认开） | `ClipboardSyncRelayUrl` 和访问口令（默认不用） |

两条路可以同时开：同一条内容从两边各来一次，只收一次。

## 安全

- **配对**：配对码只有 6 位，不直接当密钥用。两边用它走 SPAKE2 换出一把会话密钥，线路上的人（中转服务、
  同一个网里的别人）看到全部消息也算不出配对码，想冒充只能在线一次猜一个，猜错 5 次这个配对码就作废。
  会话密钥只用来把 32 字节的**组密钥**传过去，之后这组设备都拿这把组密钥。
- **内容**：每条用组密钥派生的密钥加密（XChaCha20-Poly1305），发送设备和时间一起验。不是这一组的拆不开、
  改不了；同一条重放的、时间和本机差一小时以上的丢掉。
- **局域网发现**：广播的小消息带签名（组密钥派生的 HMAC），不是同一组的认不出彼此，也没法把信引到别处。
- **存哪**：组密钥在 `sync.json`，中转服务的访问口令在 `sync-relay.key`（Linux 在 `~/.config/wowtype/`，
  macOS 在 `~/Library/Application Support/WowType/`，Windows 在 `%LOCALAPPDATA%\WowType\`），Linux、macOS 上是 0600。
  不进 `wowtype.conf`、不进日志。日志里只记收到多少字节、哪台设备发的。
- **中转服务知道什么**：有几台设备、什么时候发、每条多大。不知道内容，也不知道组密钥。

**要注意的**：

- **Linux 上密码管理器复制的密码也会被传过去。** fcitx5 的 clipboard 插件不告诉输入法哪条是密码（和「记录剪贴板历史」
  一样的原因），所以这个功能默认关。光标在密码框里时不读剪贴板。macOS、Windows 上密码管理器给剪贴板标了
  「别拿走」的不传（macOS 是 nspasteboard.org 的 ConcealedType 等，Windows 是 `ExcludeClipboardContentFromMonitorProcessing`、
  `CanIncludeInClipboardHistory`、`CanUploadToCloudClipboard`）；没标的照传。
- **踢掉一台设备**：组密钥是共用的，「取消配对」只让这台设备自己忘掉密钥。设备丢了的话，剩下的每台都取消配对，
  再重新配一次（会换一把新的组密钥）。
- 用的加密库（RustCrypto 的 `spake2`、`chacha20poly1305`）没有全部经过独立审计；协议是这个项目自己设计的。

## 设置项

| 键 | 默认 | 作用 |
|---|---|---|
| `ClipboardSync` | `False` | 总开关 |
| `ClipboardSyncLan` | `True` | 局域网直连 |
| `ClipboardSyncRelayUrl` | 空 | 中转服务的地址（`https://…`），空着不用 |
| `ClipboardSyncDeviceName` | 空 | 这台设备的名字，显示在别的设备上；空着用主机名 |
| `ClipboardSyncPaste` | `True` | 收到的也放进系统剪贴板（`Ctrl+V` 能贴）；关掉只出现在 `v` + 空格的「剪贴板」里。Windows 没有这一项，总是放进系统剪贴板 |

## 各端的情况

| | 状态 |
|---|---|
| Linux（fcitx5） | 能用。读剪贴板靠 fcitx5 自带的 clipboard 插件，每秒看一次；写系统剪贴板靠 `wl-copy`（Wayland）或 `xclip` / `xsel`（X11），都没装时只能在 `v` + 空格里选 |
| GNOME 的 Wayland 会话 | **没验证**。GNOME 不给后台程序读剪贴板的接口，fcitx5 的 clipboard 插件在这上面可能读不到别的应用里复制的内容，那样这台设备就**发不出去**（收不受影响）。以后可以让 WowType 的 GNOME 扩展来读 |
| macOS | 输入法进程每秒看一次系统剪贴板（变了才读），别的设备复制的放进系统剪贴板。配对在设置窗口「输入」页。**没在真机上试过**（设置窗口的代码只过了 CI 的编译，核心那层的封装有测试） |
| Windows | 输入法是加载进每个应用进程的 DLL，所以收发在一个后台进程里（`wowtype-settings.exe --sync-agent`）：在设置窗口「跨设备」页打开并保存时起，以后登录时自己起，关掉就退。别的设备复制的放进系统剪贴板。第一次用局域网直连时系统防火墙会问要不要放行。**没在真机上试过**（只过了 CI 的编译） |

## 为什么不传文件

评估过，这一版不做，原因：

1. **输入法贴不了文件。** 文字可以由输入法自己上屏；文件只能写进系统剪贴板，每个平台的格式都不一样，
   GNOME 的 Wayland 会话里后台程序根本写不了。
2. **Linux 上读不到。** fcitx5 的 clipboard 插件只给文字。
3. **免费的中转服务装不下。** 现在一条 16 KB，Durable Object 就够了；文件要另接对象存储（R2）、分片、续传、
   限额，自建的门槛高出一截。
4. **别人也是分开做的。** 微信输入法的「跨设备粘贴」只有文字和图片，文件走的是另一个功能「隔空传送」
   （设备之间直连，连不上才走服务器）；KDE Connect 的剪贴板同步也只有文字，文件走「分享」。

图片是可以接着做的一步（macOS、Windows 读写剪贴板里的图片都方便；Linux 要先解决读的问题）。
局域网里传文件更适合做成单独的「发送文件」，不走剪贴板。

## 排查

`wowtype-sync` 是配对用的命令行（设置界面调的就是它），也能拿来查问题：

```bash
wowtype-sync status --state ~/.config/wowtype/sync.json   # 配没配对、和谁配的
wowtype-sync listen --state ~/.config/wowtype/sync.json   # 不经输入法，直接听：收到什么打什么
wowtype-sync ping --relay https://… --relay-key-file ~/.config/wowtype/sync-relay.key
```

- **局域网里收不到**：多半是防火墙。`sudo ufw allow 39217`（UFW），或
  `sudo firewall-cmd --add-port=39217/tcp --add-port=39217/udp --permanent && sudo firewall-cmd --reload`（firewalld）。
  路由器开了「AP 隔离」、连的是访客网络时设备之间互相看不到，只能用中转服务。
- **配对时找不到另一台**：两台要在同一个局域网，另一台要正显示着配对码；或者两台都填好同一个中转服务。
- **两台设备的时间差一小时以上**会收不到（防重放），把系统时间对准。

## 实现

| 在哪 | 是什么 |
|---|---|
| `sync/` | 配对（`pairing.rs`）、加密（`crypto.rs`）、局域网（`lan.rs`）、中转服务的客户端（`relay.rs`，和互译一样走系统的 curl）、同步服务（`service.rs`）、命令行（`cli.rs`） |
| `relay/cloudflare/` | 中转服务（Cloudflare Worker + Durable Object） |
| `core/src/sync_ffi.rs` | C 接口 `wowtype_sync_*`（ABI 1.19）：同步服务，和配对（`wowtype_sync_pair_*`），见 [ABI.md](ABI.md) |
| `fcitx5-addon` | 每秒采一次剪贴板交给核心，取回别的设备复制的 |
| `settings/wowtype-config` | Linux 设置「输入」页的「跨设备复制粘贴」一组（配对调 `wowtype-sync` 命令行） |
| `macos/Sources/Shared/ClipboardSync.swift`、`App/AppState.swift`、`App/SettingsSync.swift` | macOS：核心接口的封装、输入法进程里的收发、设置窗口的配对 |
| `windows/src/settings/settings_app.cpp` | Windows：设置窗口的「跨设备」页，和后台进程 `--sync-agent` |

测试：`cargo test -p wowtype-sync`（两台「设备」在本机走局域网、走 node 里跑的真 Worker 代码）、
`scripts/addon-test.sh`（输入法和命令行起的另外两台设备互相收发）、`scripts/test-settings-gui.py`（设置界面真配对）、
`macos/test.sh`（Swift 封装真配对）、`relay/cloudflare/test/live.mjs`（对着 Cloudflare 的本地运行时或者真的部署走一遍接口）。

## 词库、输入习惯和设置同步

除了剪贴板，WowType 还能用**你自己的 WebDAV** 在多台电脑之间同步学到的词、输入习惯、自定义词和设置。
没有账号、不经过 WowType 的服务器：每台设备在云端写一份加密快照，服务商只看得到密文。默认关，
不填地址、不生成同步密钥就不联网、不建云目录，也不影响现有行为。

三端（Linux fcitx5、macOS、Windows）的入口都在设置的「同步」页，按钮和文件格式一样，可以互相同步。

### 准备 WebDAV

支持能提供 WebDAV 的服务，比如坚果云、Nextcloud、群晖（Synology）、Alist 等，Basic 认证都行（目前只支持 Basic；
只肯用 Digest 认证的服务还不行）。在设置里填：

- **地址**：WebDAV 根目录，`https://` 开头。Nextcloud 一般是 `https://服务器/remote.php/dav/files/用户名/`，
  坚果云在「账户信息 → 安全选项 → 第三方应用管理」里添加应用后拿到的 WebDAV 地址。
- **用户名**、**密码 / 应用密码**：开了两步验证的服务要用应用密码，不要用主密码。
- **[测试连接]**：成功会显示服务器可写；失败给出具体原因。地址是 `http://` 时设置里会显示黄色警告：
  **WebDAV 密码会明文经过网络**（同步的内容仍是密文）。能用 HTTPS 就用 HTTPS；自签名证书可以在高级选项里
  勾「接受自签名证书」（默认关）。

WowType 只在填的根目录下面写 `wowtype-sync/v1/`，不碰同目录的其他文件。建议给同步单独建一个目录。

### 同步密钥

第一次用点「生成新密钥」。这是一串带校验字符的密钥，只存在本机 `webdav.key`（0600）：

- 另一台设备在设置里点「输入密钥」，把同一串粘贴进去即可加入；不需要两台设备同时在线，也没有配对码。
- 密钥和「跨设备复制粘贴」的配对**不是同一把钥匙**，一个泄露不牵连另一个，两个功能可以同时用。
- **密钥丢了，云端的词库和设置就解不开了，也没法恢复**。请存进密码管理器，不要发给别人。
- 点「生成新密钥」会让旧密钥写的云端快照不可解（设置里会二次确认）。密钥和密码都不写进 `wowtype.conf`、
  不进日志、不进诊断信息、也不放命令行参数。

### 三个按钮和维护

| 按钮 | 做什么 |
|---|---|
| **同步词库** | 双向合并学到的词、输入习惯和自定义词：先读云端所有设备快照（包括自己那份）和本机文件合并，原子写回本地，再上传自己的快照。 |
| **上传配置** | 把本机 `wowtype.conf` 里的偏好项写进自己的配置快照。 |
| **下载配置** | 读云端所有配置快照，按键取最新值合并后写回本机 `wowtype.conf`；本地有还没上传的修改时会提醒，确认后覆盖（命令行传 `--force`）。想保留本地修改，先点「上传配置」再点「下载配置」。 |

v1 的「下载配置」只有“覆盖 / 取消”两种选择，还没有“先上传本地修改 / 保留本地 / 取消”的三向提示；
这个交互列为后续改进。现在要保留本地修改，先点「上传配置」再点「下载配置」。

另有维护动作 **整理云端数据**：把所有单设备快照合并成总快照 `master.wts`，把旧快照和旧总快照移到
`backups/<UTC 时间>/`，删掉 30 天前的备份，并且最多保留最近 20 个备份目录（防止目录条目太多，坚果云单目录
约 750 条会列不全）。整理时会在云端放一个 15 分钟的 `lock` 租约，另一台设备正在整理会提示稍后再试。
整理失败时不会删除没备份成功的文件。

哪个设置同步、哪个只在本机，见 [CONFIG.md 的设置同步范围](CONFIG.md#词库输入习惯和设置同步webdav)：
候选、模糊音、输入方案、中英切换、标点、语音/表情开关、翻译偏好、更新/外观等偏好项会同步；词库路径、
翻译模型路径、所有快捷键（跨平台键盘不同）、剪贴板同步设置、打字统计、开发者模式和所有密钥/密码只在本机。
某端没有的项（比如 `CandidateFontSize` 只在 macOS/Windows）在那一端忽略。

所有操作完成后都要**重启输入法**才生效：合并结果已经写到本地文件，但运行中的输入法仍用旧内存里的数据。

### 自动同步

配置好地址和密钥以后，词库和输入习惯默认自动同步（设置里的「自动同步词库」开关，`webdav.json` 的 `auto_sync`）：

- 输入法启动时补一次：距上次成功同步 ≥ 12 小时（或从未同步）才跑，刚同步过就跳过。
- 之后每 **12 小时**同步一次，每次带 0–30 分钟的随机抖动，避免几台设备整点一起打 WebDAV。
- 失败后按 30 分钟、1 小时、2 小时、4 小时……重试，最多 12 小时一次；成功一次就清零。
- 定时器每 30 分钟看一次 `next_due_ms`，没到点直接退出，不建临时目录、不发网络请求。
- **配置（`wowtype.conf`）不自动同步**，只在点「上传配置」「下载配置」时动。

手动点「同步词库」成功后也按这次成功重新计算下一次自动同步时间。

### 备份与恢复

- 每次合并前把本机旧文件复制到数据目录的 `sync_tmp/<运行>/previous/`，只保留最近一次成功运行前的一份，可以手动恢复。
- 「整理云端数据」产生的云端 `backups/` 也是密文快照，保留 30 天、最多 20 份。密钥丢了备份同样打不开。
- **换新设备 / 本机数据文件丢了，但 `webdav.json`、`webdav.key` 还在**：点「同步词库」会读回自己那份云端快照恢复。
- 想从云端备份恢复：把 `backups/<时间>/` 里的 `*.wts` 拷回同类别 `devices/` 下再同步（普通同步不读 `backups/`）。
- 想彻底清空本功能在云端的文件：命令行 `wowtype-sync webdav-reset --state <webdav.json> --yes`（危险，会删
  `wowtype-sync/v1/` 下本功能的文件，删前要确认）。

### 注意和已知限制

- **已知的异步写入限制**：v1 在保存前会先读回被外部改过的 `user.tsv` / `history.tsv` 再合并，但这只是把覆盖窗口缩窄：
  如果同步进程恰好在“读回来”和“输入法后台写完”之间落盘，两边没有共用的按文件锁，仍可能被这次存盘盖掉。
  建议同步时不要大量选词；同步完重启一次输入法最稳妥。
- 删除传播沿用 `history.tsv` 的墓碑（180 天 / 最多 2000 条）。一台设备超过半年没同步，可能把已经删掉的词带回来；
  **建议至少每半年同步一次**。
- WebDAV 只依赖最小公共集（PROPFIND / GET / PUT / MKCOL / DELETE，MOVE 可选）。有的服务要求先访问最终地址：
  307/308 只在「测试连接」和保存地址时自动跟随；普通同步遇到 301/302/307/308 都会报错，按「测试连接」给出的最终地址重新填。
- 后端支持差异：坚果云等对请求频率有上限，所以自动同步带抖动、整理时清理备份；服务器不支持的操作会明确报错。

### 排查

`wowtype-sync` 是设置界面调用的同一个命令行，也能拿来查问题：

```bash
wowtype-sync webdav-status --state ~/.config/wowtype/webdav.json          # 地址、上次成功、下次自动同步、失败次数
wowtype-sync webdav-test   --state ~/.config/wowtype/webdav.json          # 只测连接和写权限
wowtype-sync webdav-dict-sync --state ~/.config/wowtype/webdav.json \
  --data-dir ~/.local/share/wowtype --conf ~/.config/fcitx5/conf/wowtype.conf --force
```

macOS 的 `wowtype-sync` 在 `~/Library/Input Methods/WowType.app/Contents/Helpers/wowtype-sync`（设置窗口用的也是它），
Windows 在 `%ProgramFiles%\WowType\wowtype-sync.exe`；状态文件分别在 `~/Library/Application Support/WowType/`、
`%LOCALAPPDATA%\WowType\`。

- **提示用户名/密码不对（401/403）**：用了主密码或账号密码，或者服务要求应用密码；也检查用户名是否是完整邮箱。
- **地址不对 / 404**：填的是网页地址而不是 WebDAV 根地址；Nextcloud 要带 `/remote.php/dav/files/<用户名>/`。
- **同步密钥不对**：每台设备都要输入同一串密钥；刚生成过新密钥的话，其他设备要重新输入。
- **另一台设备正在整理**：等 15 分钟租约过期，或稍后重试。
- **云端有坏快照**：会跳过并提示，不会删除它；确认不需要后可以用 `webdav-reset` 清空本功能的云端文件。
- **数据没变**：自动同步 12 小时一次，手动点「同步词库」会立刻跑；操作完要重启输入法才看到新词。
- 内容和密钥安全：[隐私与安全](#安全) 里剪贴板同步的密钥规则同样适用于 WebDAV（0600、不进日志、不进诊断信息）。
