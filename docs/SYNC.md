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

---

## 数据同步设计（词库、输入习惯、设置）

> 这份文档记录实现时的协议、合并规则和取舍。使用说明见上面的「词库、输入习惯和设置同步」。

- 日期：2026-12-09
- 状态：已实现（2026-12-10）
- 范围：WowType 桌面三端（Linux fcitx5、macOS、Windows）
- 相关：`sync/`（现有跨设备剪贴板）、`core/src/learn.rs`、`core/src/lexicon.rs`、`settings/wowtype-config`、`macos/Sources`、`windows/src`

### 1. 为什么做

用户希望同一个人的几台电脑上，**学到的词、输入习惯、自定义词和设置**保持一致。现有 `sync/` 已经解决了“设备之间怎么互相信任、怎么加密、怎么传”的问题，但它只传剪贴板：一条最多 16 KB、中转服务只留 10 分钟。词库和设置是**长期保存、需要合并**的数据，不能照搬。

商用输入法（搜狗、讯飞、微信输入法）走账号 + 厂商云端；Rime 走用户自己的共享文件夹 + 每设备快照 + 本地合并；ATOK 走付费云端 + 下载合并上传。本项目没有账号、没有自己的服务器，所以选择：

> **用户自己的 WebDAV 当存储，每台设备只写自己的加密快照；同步时读所有快照、在本地合并；合并后再写回本地数据文件。**

这保留了“不经过 WowType 的服务器、内容端到端加密”，也不需要用户部署 Cloudflare Worker。

### 2. 目标与非目标

#### 目标

1. 在三端之间同步：
   - 学到的词（`user.tsv`）
   - 输入习惯（`history.tsv`：选词热度、词搭配、候选新词、忘掉的词、英文原串）
   - 自定义词（`custom.tsv`）
   - 设置（`wowtype.conf` 里的偏好项）
2. 内容在设备上加密后再上传；WebDAV 服务商只看到密文、文件名、大小和时间。
3. 同步密钥由本机生成，用户抄到另一台设备；不依赖账号，也不依赖两台设备同时在线。
4. 兼容尽量多的 WebDAV 服务（Basic/Digest 认证；ETag、LOCK、MOVE 都当可选；允许 HTTP）。
5. 每台设备只写自己的快照，普通同步不发生写冲突。
6. 删除在正常同步频率下能传播：删掉的词、恢复默认的设置不会从别的设备“复活”；长于现有 180 天墓碑窗口的离线设备是已知例外（§10.1、§20）。
7. 对现有输入流程和项目结构影响尽量小：
   - 不要求实时/长连接；词库用“启动时 + 每 12 小时”一次的轻量同步，配置仍只在用户点按钮时上传/下载；
   - 不要求进程内热重载，重启输入法后生效可以接受；
   - 同步逻辑集中在 `wowtype-sync` 命令行，三端设置界面只调用它；
   - 不改输入会话、候选、排序的代码路径。

#### 非目标

- 不做账号、不做 WowType 运营的服务器。
- 不做手机端（本项目目前只有桌面三端）。
- 不实时同步；词库在启动时和每 12 小时自动同步一次，配置仍只在用户点按钮时上传/下载。
- 不同步剪贴板历史、打字统计（`stats.json`）、最近 emoji、语音模型、翻译模型。
- 不自动下载设置；设置的上传/下载是显式操作。
- 不支持只提供 OAuth 的 WebDAV 服务（Box 等）。
- 不合并语音模型、词库大文件（`lexicon.tsv`、`words.lm` 等）——这些是安装包数据，不是个人数据。

#### 反目标（技术上能跑但不接受）

- 静默覆盖用户本地的学习数据、丢词。
- 把明文词库、设置、密钥或 WebDAV 密码放到服务器上。
- 依赖 `LOCK`、`If-Match`、`MOVE` 才能正确工作（各家 WebDAV 支持不一致）。
- 启动时因为网络慢而卡住输入法。
- 改坏现有 `user.tsv` / `history.tsv` / `custom.tsv` / `wowtype.conf` 的格式。

### 3. 已定的产品决定

1. 采用 WebDAV + 每设备加密快照。
2. 词库在启动时补一次（距上次成功 ≥ 12 小时才跑），并每 **12 小时**定时同步；设置里保留手动按钮。配置不自动同步。
3. 同步工作在数据目录下的 `sync_tmp/` 里做，合并结果再原子替换到本地数据文件；重启输入法后生效。
4. 设置里的按钮：
   - **同步词库**（学到的词 + 输入习惯 + 自定义词，双向合并）
   - **上传配置**（本机设置 → 自己的配置快照）
   - **下载配置**（云端所有配置快照 → 合并 → 本地配置）
   - 另有维护动作 **整理云端数据**（原“合并云端数据”按钮）：把所有单设备快照合并成总快照、备份旧快照、删除一个月前的备份。
5. 不同内容分开存、分开操作：词库/习惯与设置不放在同一个快照里。
6. 同步密钥由本机随机生成，用户复制/输入；支持 HTTP，但设置里明确警告。
7. 删除墓碑沿用现有 `history.tsv` 的规则（180 天 / 最多 2000 条），不新增更长的同步墓碑。长时间离线（超过半年）的设备可能让删掉的词复活；文档写明“建议至少每半年同步一次”，以后需要时再升级到更长的同步墓碑。

### 4. 方案比较

| 方案 | 云端 | 优点 | 代价 | 结论 |
|---|---|---|---|---|
| **A. WebDAV + 每设备加密快照** | 用户自己的 WebDAV（坚果云、Nextcloud、群晖、Alist 等） | 无账号、无自建服务、跨网络、换新设备可拉回、复用现有加密 | 用户要有 WebDAV；各家兼容性要测 | **采用** |
| B. 现有中转升级为持久存储 | 自建 Cloudflare Worker + Durable Object | 配对即用 | 要部署、要长期存储、有配额成本 | 以后可作为第二个存储后端 |
| C. 本地共享目录 | iCloud / Dropbox / Syncthing 文件夹 | 几乎不用写网络代码 | 换新设备要旧设备在线；路径/冲突副本麻烦 | 不作为 v1 |
| D. 账号云 | WowType 运营服务器 | 体验最好 | 运营成本、隐私承诺、与项目原则冲突 | 不做 |

选 A 的核心理由：它是唯一同时满足“无账号、不经过 WowType 服务器、跨网络、换新设备能拉回”的方案，而且现有 `sync/src/crypto.rs` 的 XChaCha20-Poly1305、HKDF、随机数可以直接复用。

### 5. 总体结构

#### 5.1 同步类别

两个独立类别，云端路径、按钮、快照、备份都分开：

| 类别 | 内容 | 操作 |
|---|---|---|
| `dict` | `user.tsv`、`history.tsv`、`custom.tsv` | 同步词库（双向） |
| `config` | `wowtype.conf` 里的偏好项 | 上传配置、下载配置 |

“同步词库”里的“词库”按用户可见范围包括输入习惯和自定义词；设置界面副标题写清楚，避免误解。

#### 5.2 WebDAV 目录

用户填的地址是“根目录”，WowType 在下面建自己的子目录：

```text
<用户填的根>/
  wowtype-sync/
    v1/
      meta/
        keycheck.wts            # 用同步密钥加密的已知明文，先验密钥对不对
      dict/
        devices/
          <device-id>.wts       # 每台设备只写自己这一份
        master.wts              # “整理云端数据”生成的合并基线（可选读）
        backups/
          20261209T101500Z/     # 整理时把旧的单设备快照和旧 master 移到这里
        lock                    # 整理时的租约（明文 JSON，只放设备号和时间）
      config/
        devices/
          <device-id>.wts
        master.wts
        backups/
          20261209T101500Z/
        lock
```

- 文件名全部 ASCII：`device-id` 是 8 字节随机数的十六进制（16 个字符）；备份目录名是 UTC 时间 `YYYYMMDDTHHMMSSZ`。
- 普通同步只读 `devices/` 和 `master.wts`，**不读 `backups/`**。
- 不删除、不修改用户根目录里的其他文件；所有写操作都在 `wowtype-sync/v1/` 下面。
- 云目录按需创建（`MKCOL`），已存在（405）不算错。

#### 5.3 本地文件

配置目录（Linux `~/.config/wowtype/`，macOS `~/Library/Application Support/WowType/`，Windows `%LOCALAPPDATA%\WowType\`）：

| 文件 | 内容 | 权限 |
|---|---|---|
| `webdav.json` | 地址、用户名、设备号、设备名、上次同步时间、ETag 缓存、配置基线、自动同步开关、下次定时同步时间、失败次数 | 0600 |
| `webdav.key` | 同步密钥（一行） | 0600 |
| `webdav.pass` | WebDAV 密码/应用密码（一行） | 0600 |
| `webdav-status.json` | 最近一次同步的结果摘要（给设置界面显示，不含秘密） | 0600 |
| `webdav.lock` | 本机同步互斥锁（create-new 锁文件 + 过期接管，不引入新依赖），同一用户同一时间只跑一个同步进程 | 0600 |

数据目录（Linux/macOS/Windows 各自的 WowType 数据目录）：

| 路径 | 内容 |
|---|---|
| `sync_tmp/` | 同步临时工作区，0700；应用不读它 |
| `sync_tmp/<run>/downloads/` | 下载的密文快照 |
| `sync_tmp/<run>/merged/` | 合并后的明文数据文件（成功安装后删除） |
| `sync_tmp/<run>/previous/` | 本次安装前的旧文件副本（只留最近一次成功运行前的一份） |

`sync_tmp/` 放在数据目录下是为了和 `user.tsv`、`history.tsv` 等在同一文件系统，方便原子替换；应用现有的数据文件扫描不会把它当成词库文件。

### 6. 同步密钥与加密

#### 6.1 同步密钥

- 首次配置时本机生成 **20 字节（160 位）随机数**，用 `getrandom`。
- 显示格式：Crockford Base32，32 个数据字符 + 1 个校验字符，按 4 个一组加连字符：
  `ABCD-EFGH-IJKM-NPQR-STVW-XYZ2-3456-789A-B`
  - 输入时忽略连字符和空格，大小写不敏感；Crockford 把 `I`/`L` 当 `1`、`O` 当 `0`。
  - 校验字符用 Crockford 的 mod 37 校验符号；输错时直接提示“密钥格式不对”，不用等到解密失败。
- 密钥存 `webdav.key`（0600），只在设置界面显示/复制；不写进 `wowtype.conf`、不进日志、不进诊断信息、不上传。
- 另一台设备在设置里输入这串密钥即可加入；不需要两台设备同时在线，也不需要配对码。
- 密钥和剪贴板同步的组密钥**分开**：一个泄露不牵连另一个。剪贴板继续用 `sync.json` 里的组密钥。
- 丢失密钥 = 云端快照解不开。设置界面在显示密钥时明确写：“这串密钥丢了，云端的词库和配置就无法恢复；请存到密码管理器。”

**生成新密钥的顺序**（不能把云端的 `keycheck.wts` 留在旧密钥上，否则新密钥永远同步不了）：

1. 生成新密钥，先原子写入本机 `webdav.key`（旧密钥在内存里留着，失败回滚）。
2. 用新密钥生成 `meta/keycheck.wts` 并上传覆盖。失败：本机已是新密钥、云端还是旧 keycheck；提示“再点一次生成新密钥/重试上传”，其他设备在成功前仍能用旧密钥。
3. 成功：本机后续用新密钥；其他设备下次同步会在 keycheck 处报“同步密钥不对”，必须输入新密钥。
4. 旧快照留在云端不动，新密钥读它们会解密失败，按“坏快照”跳过并警告。想彻底清空时用文档里的 `webdav-reset`（删除 `wowtype-sync/v1/` 下本功能自己的文件，需二次确认），不在 v1 的设置界面里提供。

#### 6.2 数据密钥

- 用 HKDF-SHA256 从同步密钥派生：
  - 数据密钥：`derive(sync_key, b"wowtype-webdav-data-v1")`
  - 密钥检查密钥：`derive(sync_key, b"wowtype-webdav-keycheck-v1")`
- 复用 `sync/src/crypto.rs` 的 `seal_with` / `open_with`（XChaCha20-Poly1305，24 字节随机 nonce）。
- 文件格式：

```text
WTS2 | version u8 | kind u8 | device-id 8B | created-ms u64 | nonce 24B | ciphertext+tag
```

  - `kind`：`1` = dict、`2` = config、`3` = master、`4` = keycheck。
  - AAD = 上面的头部（`WTS2` 到 `created-ms`）。**AAD 不包含物理路径**，这样快照被移到 `backups/` 后仍能解开。
  - `master` 的 device-id 用执行整理的那台设备的 id。
- 加密前先 gzip 压缩 JSON（`flate2`，纯 Rust 后端）；解密后解压。
  - 解压上限 32 MiB，密文文件上限 16 MiB；超过的跳过并报错，防止压缩炸弹和误传大文件。
  - 如果不想增加 `flate2` 依赖，可以先不做压缩；但历史文件可能到 1–2 MB，坚果云有流量配额，建议做。
- `keycheck.wts`：用密钥检查密钥加密固定明文 `b"wowtype-webdav-key-v1"`，AAD = `b"keycheck"`。
  - 云端有其他快照但 keycheck 不存在时，尝试解密任意一份快照来判断密钥；能解开就补写 keycheck。
  - keycheck 存在但解不开：直接提示“同步密钥不对”，不要再逐份试。

#### 6.3 WebDAV 凭据

- 用户名 + 密码/应用密码存 `webdav.pass`（0600）。推荐用户用应用密码，不要用主密码。
- 调用 `curl` 时用 `-K -` 从标准输入传配置（和 `relay.rs` 一样），密码不出现在 `ps` 的参数里。
- 设置界面的“测试连接”只发 `PROPFIND` 到根目录，不读也不写用户文件。

### 7. 快照格式

加密前的 JSON（版本 1）：

```json
{
  "format": "wowtype-webdav",
  "version": 1,
  "kind": "dict",
  "device_id": "0123456789abcdef",
  "created_ms": 1765300000000,
  "user_words": [
    {"pinyin": "ni hao", "word": "你好", "freq": 5000}
  ],
  "history": {
    "words": [
      {"word": "你好", "count": 3.0, "last_used_ms": 1765290000000}
    ],
    "pairs": [
      {"prev": "你好", "cur": "世界", "count": 1.0, "last_used_ms": 1765290000000}
    ],
    "new_words": [
      {"word": "霜频阁", "pinyin": "shuang pin ge", "at_ms": 1765200000000}
    ],
    "forgotten": [
      {"word": "旧词", "at_ms": 1765280000000}
    ],
    "english": [
      {"text": "Verah", "count": 1.0, "last_used_ms": 1765290000000, "learned": false}
    ]
  },
  "custom_words": [
    {
      "code": "zi jie tiao dong",
      "word": "字节跳动",
      "freq": 5000000.0,
      "order": 1.0,
      "updated_ms": 1765290000000,
      "deleted_ms": null,
      "device_id": "0123456789abcdef"
    }
  ],
  "settings": []
}
```

- `kind` 为 `config` 时，`user_words` / `history` / `custom_words` 为空，`settings` 非空。
- `settings` 条目：

```json
{"key": "PageSize", "value": "9", "updated_ms": 1765290000000, "device_id": "0123456789abcdef"}
```

  - `value` 为 `null` 表示“恢复默认/删除这一项”。
- 所有时间都是 epoch 毫秒、本机墙钟。时钟偏差的处理见 §10.4。
- 读取时跳过不认识的行/条目；格式 `version` 大于 1 时整份拒绝，提示升级 WowType。
- 快照是**完整状态**，不是增量。每台设备上传自己的完整状态；合并靠 max/LWW。文件大小由现有淘汰规则控制（`history.tsv` 的 `PRUNE_HEAT`、`MAX_WORDS`、`MAX_PAIRS`、`MAX_ENGLISH`，`user.tsv` 的 `MAX_WORDS`）。

### 8. WebDAV 兼容层

#### 8.1 只依赖最小公共集

实现只依赖：

- 认证：HTTP Basic；能自动协商 Digest 更好（`curl --anyauth`）。
- 方法：`PROPFIND`（Depth: 1）、`GET`、`PUT`、`MKCOL`、`DELETE`。
- `MOVE` 可选（整理备份时优先用，失败回退）。
- `ETag` / `Last-Modified` 只用于跳过下载，**不用于保证正确性**。
- 不用 `LOCK`、`If-Match` 做互斥；整理时用 `If-None-Match: *` 创建租约文件，服务不支持时退化为“读-比较-写”，冲突概率很低（整理是低频手动操作）。

#### 8.2 已知差异与应对

| 差异 | 例子 | 应对 |
|---|---|---|
| 强/弱 ETag | Nextcloud 有 `OC-ETag`、Apache `-gzip` 后缀；群晖/Apache 返回 `W/` 弱 ETag | 只把 ETag 当缓存键；不拿它做 `If-Match` |
| 没有 ETag | 一些简单 WebDAV 实现 | 每次 GET；快照数量少、文件小，可接受 |
| `PROPFIND` 条目多时列不全 | 坚果云单目录约 750 条会加载不全 | 目录里只放少量固定文件；备份每月清理，不堆积 |
| `MOVE` 不支持 | 部分服务返回 405/501 | GET + PUT + 校验 + DELETE |
| 重定向 | HTTP→HTTPS、补末尾斜杠 | 先 `PROPFIND` 解析最终地址；`PUT` 遇到 301/302 直接报错，要求用户改用最终地址；只安全跟随 307/308 |
| 2FA | pCloud 开 2FA 后 WebDAV 受限 | 文档建议用应用密码；不支持 OAuth |
| 自签名证书 | 自建 NAS 常见 | 默认校验 TLS；高级选项“接受自签名证书”（`curl -k`），默认关，开启时警告 |
| HTTP | 用户明确允许 | 允许 `http://`；设置里警告“WebDAV 密码会明文发送”，内容仍是密文 |
| 路径编码/大小写 | 中文名、URL 编码、Unicode 规范化 | 全部 ASCII 文件名；只拼固定路径；拒绝 `..` |
| 单文件大小/配额 | 有的服务有上限 | 文件上限 16 MiB；507/413 给明确错误 |

#### 8.3 `curl` 封装

- 复用现有“起 `curl` 子进程”的模式（`relay.rs`、翻译）。
- 公共参数：`--silent --show-error --fail-with-body`（或手动看退出码）、连接超时 10 秒、总超时 60 秒、最多重试 2 次（只对网络错误和 5xx，4xx 不重试）。
- 认证：`--anyauth -u <user>:<pass>`，密码从 `webdav.pass` 读入后通过 `-K -` 的标准输入传；**不进 argv**。
- `PROPFIND` 请求体：

```xml
<?xml version="1.0" encoding="utf-8"?>
<d:propfind xmlns:d="DAV:">
  <d:prop><d:resourcetype/><d:getetag/><d:getlastmodified/><d:getcontentlength/></d:prop>
</d:propfind>
```

- 响应解析：不引入 XML 依赖，写一个小的标签扫描器，按“本地名”匹配 `href`、`getetag`、`getlastmodified`、`getcontentlength`、`collection`，解码 `&amp;` 等实体。只处理 Depth: 1 的扁平列表。
- 错误映射：
  - 401/403 → “用户名、密码或应用密码不对，或者没有写权限”
  - 404 → “地址不对，或者根目录不存在”
  - 405/501 → 该操作不支持（`MKCOL` 已存在不算错；`MOVE` 回退）
  - 507/413 → “云端空间不够/文件太大”
  - 返回 HTML → “这个地址不是 WebDAV 服务”
  - TLS 证书错误 → 提示检查地址，或使用高级选项（自签名）

### 9. 流程

#### 9.1 普通同步词库（“同步词库”按钮）

前置：`webdav.json`、`webdav.key`、`webdav.pass` 都在；地址可用。

1. 先取本机锁 `webdav.lock`（阻塞最多 5 秒；拿不到就报“另一个 WowType 同步正在进行”）。建 `sync_tmp/<run>/`，清理上次失败留下的明文；下载目录 0700。
2. `PROPFIND` 根目录，必要时 `MKCOL` 建 `wowtype-sync/v1/{meta,dict/devices,config/devices,dict/backups,config/backups}`。
3. 读/校验 keycheck；不对就报“同步密钥不对”，结束（不改本地文件）。
4. `PROPFIND dict/devices/`，列出 `*.wts`。**包括自己的那份也读**：本机数据文件丢了、`webdav.json`/`webdav.key` 还在时，自己的云端快照是唯一的恢复来源；合并是幂等的，多读一份不会改变结果。按 ETag/Last-Modified 缓存决定是否 GET；下载到 `downloads/`。
5. 逐份解密、解压、解析；坏文件/密钥不对/版本不支持的跳过并记入警告，不删除云端文件。
6. 读本地 `user.tsv`、`history.tsv`、`custom.tsv`（用核心的解析函数；读不了的行跳过，和现有 `read_lines_lossy` 行为一致）。
7. 按 §10 的规则合并：云端所有快照 + 本地当前状态。
8. 用核心的序列化函数写出 `merged/user.tsv`、`merged/history.tsv`、`merged/custom.tsv`；再读回来校验一遍（条数、格式）。
9. 把当前本地三个文件复制到 `previous/`（只留这一次）；用 `fsutil::write_atomic` 逐个安装到数据目录。
10. 用合并后的状态生成本机的完整 dict 快照，加密压缩后 `PUT` 到 `dict/devices/<device-id>.wts`。**先安装本地、再上传**：上传失败时本地合并仍然有效，界面报“本地已更新，云端上传失败，可重试”。
11. 更新 `webdav.json`：上次同步时间、ETag 缓存、custom 基线（见 §10.3）。
12. 删除本次运行目录（成功时）；`previous/` 保留到下次成功同步前。
13. 返回一行 JSON/文本摘要：读了几台设备、合并后条数、上传字节数、跳过/警告、是否需要重启。

说明：

- 本机快照是**合并后的完整状态**，不是只包含本机新增。这样新设备只读一份也能拿到全量（加上其他设备的最新快照）。
- 如果本地输入法正在运行，内存里可能还有没存盘的最近几次学习（现有存盘是每 N 次上屏/定时）。这次同步读不到它们；输入法下次存盘时会写回，下一次同步再带走。不会丢，只是晚一轮。
- 云端没有任何快照时，第 4–7 步退化为“读本地、写自己的快照”。

#### 9.2 上传配置（“上传配置”按钮）

1. 前置检查同 §9.1；不需要下载云端配置。
2. 读本地 `wowtype.conf`，按 `spec/config.json` 的读取规则解析；只取 `sync=true` 的键。
3. 读 `webdav.json` 里的配置基线 `config_baseline`（上次上传/下载时这些键的值和时间）。
4. 对每个同步键：
   - 当前值（缺省或等于默认值 → `null`）和基线不同：`updated_ms = 当前时间`，`device_id = 本机`。
   - 相同：沿用基线的 `updated_ms` / `device_id`，不要刷新时间，避免把没改过的键“顶到最新”。
   - 基线里有、现在变成默认/缺省的键：记一条 `value = null`，时间取当前时间（删除/恢复默认要传播）。
5. 生成完整 config 快照（基线里所有键 + 本次变化），加密压缩后 `PUT` 到 `config/devices/<device-id>.wts`。
6. 更新 `config_baseline`。
7. 返回摘要：上传了多少项、其中新改多少项。

注意：

- 明确是“上传本机这一份”，不在服务端做合并。其他设备的快照不动；它们下次“下载配置”时会按时间合并。
- 新设备第一次上传时，基线为空：只上传**非默认值**的键。这样不会把一台新设备的默认设置覆盖到其他设备。
- 上传不会改本地 conf。

#### 9.3 下载配置（“下载配置”按钮）

1. 前置检查；`PROPFIND config/devices/`，下载所有 `*.wts`（含 `master.wts` 如果存在），解密解析。
2. 合并：每个键取 `updated_ms` 最大的一条；时间相同按 `device_id` 字典序稳定决定；`value = null` 表示删除该键（恢复默认）。
3. 读本地 conf 和 `config_baseline`，检查本地是否有**未上传的修改**（当前值 ≠ 基线值）。
   - 没有：直接应用。
   - 有：默认**中止**，列出冲突的键，提示“先上传本机配置，或确认覆盖本地未上传的修改”。设置界面给两个选项：“先上传再下载” / “覆盖本地” / “取消”。
4. 把合并结果写进 `sync_tmp/<run>/merged/wowtype.conf`：
   - 只改 `sync=true` 的键；`key=local` 的键、注释、`[分组]`、不认识的键原样保留。
   - 顶层键才改，`[Hotkey]` 等分组里的同名行不动。
   - 值按 `spec/config.json` 的格式写（布尔 `True`/`False`、数字十进制、字符串需要时加引号）。
   - 读回解析一遍，确认每个写入的键都被正确读到。
5. 复制旧 conf 到 `previous/`，用 `fsutil::write_atomic` 安装。
6. 更新 `config_baseline` 为合并后的键值。
7. 返回摘要：改了哪些键（最多列前 N 个）、跳过了哪些本机键。
8. 提示“重启输入法后生效”。设置界面自己重新读一遍 conf，刷新控件。

边界：

- 云端没有 config 快照：提示“云端还没有配置”，不动本地。
- 某台设备的快照坏了：跳过并警告；不要因为它中止其他快照的合并。
- 时间在未来超过 1 小时的条目：警告；默认仍然采用（保持简单），但界面上标出“某台设备时间不准”。实现者可以选择跳过这类条目并在文档里写清楚。
- 设置窗口开着时不要下载：界面在下载前提示关闭设置窗口（或由设置界面自己先保存并重新加载）。避免窗口里的旧值在下次保存时覆盖刚下载的配置。

#### 9.4 整理云端数据（“整理云端数据”维护按钮）

按类别（dict / config，可勾选）执行：

1. 先做一次该类的正常操作：
   - dict：§9.1 同步词库；
   - config：§9.2 上传配置（保证本机最新变化在云端）。
2. 建租约：`PUT <cat>/lock`，带 `If-None-Match: *`，内容是 `{"device_id":"...","at_ms":...}`。
   - 412：读现有 lock；如果 `at_ms` 在 15 分钟内且不是本机，报“另一台设备正在整理”；超过 15 分钟视为过期，覆盖。
   - 服务不支持 `If-None-Match`：GET 后比较，再 PUT（尽力而为）。
3. `PROPFIND devices/`，下载并合并所有单设备快照 + 现有 `master.wts`，生成新的 master 快照（完整状态）。
4. 加密压缩 `PUT <cat>/master.wts`。**先上传 master，再动旧文件**；这样中途失败也不会丢数据。
5. 把旧的 `devices/*.wts` 和旧 `master.wts` 移到 `<cat>/backups/<UTC>/`：
   - 优先 `MOVE`；
   - 不支持时 `GET` + `PUT` 到备份路径 + 校验大小/内容 + `DELETE` 原文件；
   - 任何一个文件失败：中止，保留原文件，报告“部分快照已备份，master 已上传；可重试”。不要删没备份成功的文件。
6. 把本机当前的完整快照重新 `PUT` 到 `devices/<device-id>.wts`（整理后本机仍是一份正常快照）。
7. 清理备份：`PROPFIND <cat>/backups/`，删除目录名早于 30 天的；另外最多保留最近 20 个备份目录（防止用户频繁点和坚果云目录条目上限）。
   - 只删我们自己命名格式的目录；解析不了的名字不碰。
   - 删除失败只警告，不中止。
8. `DELETE <cat>/lock`（失败也无所谓，会过期）。
9. 返回摘要：合并了几台设备、备份目录名、删了几个旧备份。

说明：

- `master.wts` 是**合并基线/加速文件**，不是唯一的写入目标。每台设备之后照旧写自己的 `devices/<id>.wts`。
- 普通同步会把 `master.wts` 也当作一份输入参与合并（幂等：max/LWW 下重复合并不会改变结果）。如果 master 的时间比所有设备快照都新，可以先读 master 再读设备快照；v1 为了简单可以全部读。
- 备份里的文件不参与普通同步；恢复只能手动（或以后加 CLI `webdav-restore-backup`）。
- 退役设备的旧快照被移进备份后，它就不再参与合并；如果它以后又上线，会重新写自己的快照。删除墓碑保证它不会把删掉的词带回来。

#### 9.5 启动与定时同步

触发方式：

1. **启动时**：自动同步开着、地址/密钥齐全，并且距上次成功同步 ≥ 12 小时（或从未同步）→ 后台跑一次词库同步。刚同步过就跳过，等定时器到点。启动同步是“补一次”，不是每次启动都同步。
2. **每 12 小时**：自动同步开着时，按 `next_due_ms` 定时跑词库同步。
3. **手动**：设置里的“同步词库”随时跑，忽略 `next_due_ms`。

**时间计算**

- `next_due_ms = last_attempt_ms + 12h + jitter`，jitter 是 0–30 分钟的随机值，避免几台设备整点一起打 WebDAV（坚果云有请求频率限制）。
- 失败重试：失败后 `next_due_ms = now + min(12h, 30min × 2^failures)`（30 分钟、1 小时、2 小时、4 小时……最多 12 小时）；成功一次就清零失败次数。
- 机器睡眠/休眠错过时间点：唤醒后下一次轮询发现 `now >= next_due_ms` 就补一次，不会补多次。
- 系统时间往后跳很多：如果 `now` 比 `next_due_ms` 晚超过 24 小时，视为“错过”，只跑一次。

**谁负责定时器**

不新增长期守护进程；挂在各端本来就长期运行的组件上：

- **Linux**：fcitx5 插件进程里加一个轻量线程，每 30 分钟醒一次，调用
  `wowtype-sync webdav-dict-sync --state ... --data-dir ... --conf ... --periodic`。
  真正是否同步由 CLI 看 `next_due_ms` 决定；没到点就直接退出（几毫秒）。
- **macOS**：`AppState` 里加一个 `Timer`/`DispatchSourceTimer`，同样每 30 分钟调用一次 `--periodic`。
- **Windows**：复用现有的单例代理 `wowtype-settings.exe --sync-agent`。现在它只在 `ClipboardSync` 开着时随登录启动；改成“`ClipboardSync` 或 WebDAV 自动同步任一开着就启动”。代理里加 30 分钟定时器，调用 `wowtype-sync.exe ... --periodic`。TSF 的每个应用进程不各自起定时器。
- 每 30 分钟轮询而不是“算好 12 小时睡过去”，是为了处理睡眠、系统时间变化、进程被挂起；CLI 没到点会立刻退出，开销可以忽略。

**其他**

- **并发**：所有同步（启动、定时、手动、上传/下载配置、整理）都先取本机锁 `webdav.lock`；拿不到就退出并报告“另一个同步正在进行”。云端租约只负责“整理”这一类跨设备互斥，本机锁负责同一台设备上的进程互斥，两者不能互相替代。
- 只同步 `dict`，**不自动下载配置**（避免设置被悄悄改掉）。
- 不阻塞输入：输入法照常加载本机数据；后台进程成功后写文件。结果在**下次启动**生效；如果它恰好在引擎读完学习数据之前完成，则本次生效。
- 失败只在 `webdav-status.json` 和设置界面显示，不弹窗打扰输入。
- 启动/定时同步也受 §12 的“运行中输入法覆盖”保护。
- 设置界面显示“上次同步”“下次自动同步”“最近的错误”；自动同步关掉后，定时器仍会按 30 分钟醒来，但 CLI 看到开关关着会立即退出。
- 手动“同步词库”成功后同样更新 `last_attempt_ms` / `last_success_ms` / `next_due_ms`，下一次定时从这次成功往后算 12 小时。

### 10. 合并规则

#### 10.1 `history.tsv`

复用并扩展现有 `core/src/learn.rs` 的语义：

| 数据 | 合并规则 |
|---|---|
| `w` 词热度 | 同一词取 `last_used_ms` 较大的；时间相同取 `count` 较大的 |
| `p` 词搭配 | 同一 `(prev, cur)` 取 `last_used_ms` 较大的；时间相同取 `count` 较大的 |
| `n` 候选新词 | 同一词保留**最早**的 `at_ms`（和现有 `or_insert` 一致） |
| `f` 忘掉的词 | 同一词取**最大**的 `at_ms` |
| `e` 英文原串 | 同一 key 取 `last_used_ms` 较大的；时间相同 `learned` 取或、`count` 取大 |
| 合并后 | 用合并后的 `forgotten` 执行 `apply_forgotten`：忘掉之前学到的词/搭配/新词去掉；忘掉之后又用过的保留 |
| 序列化 | 用 `history_text_with` 现有的淘汰规则（`PRUNE_HEAT`、过期新词、`MAX_*`） |

注意：`f` 行本身受现有 `FORGOTTEN_TTL_MS`（180 天）和 `MAX_FORGOTTEN`（2000）限制。一台离线超过 180 天（或之后有 2000 条更新的忘记记录）的设备，可能把删掉的词从 `user.tsv` 带回来。**已决定采用方案 A**：不新增同步专用墓碑，沿用现有规则；文档和建议里写明“至少每半年同步一次”。以后需要更强的保证时，再按 §20 的 B/C 升级快照格式。

实现上把 `load_history_with` 里逐行解析的部分抽成一个“从行迭代器读入”的函数，文件和快照共用，避免两套格式逻辑。

#### 10.2 `user.tsv`

| 情况 | 规则 |
|---|---|
| 同一个词两边都有 | 取 `freq` 较大的；`freq` 相同而拼音不同，取 `history` 里 `last_used_ms` 较新的；再相同按拼音字典序 |
| 只在一边有 | 保留 |
| 合并后的 `forgotten` 里有这个词，且忘掉时间 ≥ 该词在 history 里的 `last_used_ms`（没有则 0） | 去掉 |
| 非法拼音/含 tab/换行 | 跳过（和 `UserLexicon::check_word` / `storable` 一致） |

`user.tsv` 没有自己的时间戳；用 `history` 的 `last_used_ms` 作为“最后使用”的代理。

#### 10.3 `custom.tsv`

因为格式里没有时间戳，用 `webdav.json` 里的 `custom_baseline` 做差分。**基线必须保存墓碑和 device_id**，不能只存活着的词：

```json
{"code": "mail", "word": "hello@example.com", "freq": 5000000.0,
 "order": 1.0, "updated_ms": 1765290000000, "deleted_ms": null,
 "device_id": "0123456789abcdef"}
```

| 情况 | 规则 |
|---|---|
| 本机新增的词 | `updated_ms = now`，`order = max(order)+1`，`device_id = 本机` |
| 本机改了编码/频次 | `updated_ms = now`，`order` 沿用 |
| 本机删了基线里有的词 | 记墓碑：`deleted_ms = now`，`updated_ms = now`，`device_id = 本机` |
| 没改 | 沿用基线的时间/顺序/device_id |
| 云端同一词（按 `word` 做键）多份 | 取 `updated_ms` 最大的；时间相同按 `device_id` 字典序；如果胜者的 `deleted_ms` 不为空且 ≥ `updated_ms`，视为删除 |
| 顺序 | 合并后按 `order` 升序，`order` 相同按 `word` 字典序；写回 `custom.tsv` 用这个顺序 |
| 墓碑保留 | 快照里始终带上所有未过期的墓碑；v1 不设过期时间（自定义词数量小），每个快照的体积可接受 |

**没有 `custom_baseline` 的第一次同步**（新装、恢复备份、`webdav.json` 丢了）：

- 本机已有的词一律当成“最老”：`updated_ms = 0`，`device_id = 本机`，`order` 按文件行序。
- 这样云端任何活着的词/墓碑（时间 > 0）都赢；本机独有的词仍然保留并上传。
- 第一次同步之后的新增/修改才用 `now`。
- 如果用户希望本机数据强行覆盖云端，v1 不提供“强制上传”；先完成一次同步，再在设置里重新编辑那几个词即可。

`code`（拼音或 `mail` 这类自定义编码）和 `freq` 是词条属性；同一个词改了编码就是正常的更新，不需要先删后加。

`freq` 是 `custom.tsv` 的可选第三列。快照和基线保留它；写回时：
- 本地没变的词，保留本地原行的第三列；
- 从别的设备合并进来的新词/改动词，按快照里的 `freq` 写；
- 没有 `freq` 时用 `CUSTOM_WORD_FREQ`。

Linux 的设置界面目前保存时会丢掉第三列；这是既有行为，但为了让跨设备同步不把用户手写的频次弄丢，需要让 `settings/wowtype-config` 的 `write_custom_words` 对没改动的行保留原来的列（macOS/Windows 已经保留未动的原始行）。这是本设计附带的一个小修复，加一条测试。

#### 10.4 设置（`config`）

| 情况 | 规则 |
|---|---|
| 同一键多份 | 取 `updated_ms` 最大的；时间相同按 `device_id` 字典序（稳定） |
| 胜者是 `null` | 从本地 conf 删掉这个键（读取时回到默认） |
| 本地基线 vs 当前值 | 不同就是“本机有未上传的修改”，下载前要确认（§9.3） |
| 上传时未改的键 | 不刷新 `updated_ms` |
| 时钟偏差 | 超过本机时间 +1 小时的条目在界面警告；v1 仍按时间合并 |

#### 10.5 时钟

所有合并都依赖墙钟（现有 `history.tsv` 也是如此）。两台设备时间差太大时，LWW 可能选错。处理：

- 快照里的 `created_ms` 和条目时间超过本机 +1 小时：警告；
- 剪贴板同步已有“差一小时以上不收”的规则，这里不直接复用（数据同步是离线合并），但界面要提示用户对时；
- 不引入 HLC/版本向量，保持和现有数据格式一致；如果以后问题明显，再升级格式版本。

### 11. 设置同步范围

在 `spec/config.json` 每个设置项上加 `"sync": true | false`；Rust 侧维护一份同样的键表，测试对照 spec，防止漂移。

**同步（偏好项）**

- 候选：`CandidateLayout`、`ArrowKeys`、`PageSize`、`CandidateFontSize`、`PageKeysMinusEqual`、`PageKeysBracket`、`PageKeysCommaPeriod`、`PageKeysTab`
- 模糊音/纠错：`Fuzzy`、`FuzzyZh`、`FuzzyCh`、`FuzzySh`、`FuzzyNL`、`FuzzyFH`、`FuzzyRL`、`FuzzyAn`、`FuzzyEn`、`FuzzyIn`、`FuzzyIan`、`FuzzyUan`、`FuzzyUn`、`FuzzyAnAi`、`FuzzyHuangWang`、`FuzzyUnIong`、`FuzzyEngOng`、`TypoCorrection`、`RareExtChars`
- 输入方案：`InputScheme`、`ShuangpinScheme`、`ShuangpinShowKeys`、`ShuangpinAbbrev`、`WubiAutoCommit`、`WubiHint`、`InlineSpaceSeparator`
- 模式/标点：`ShiftToggle`、`InitialMode`、`WindowMode`、`Traditional`、`PunctuationStyle`、`SelectKeys`、`PickChar`、`AutoPairPunct`
- 辅助：`Association`、`DateTime`、`Calculator`、`Toolbar`、`ClipboardHistory`、`AutoSpace`、`AutoSpaceLetters`、`AutoSpaceDigits`
- 语音/表情：`Voice`、`VoiceSilenceTimeout`、`VoiceCopy`、`EmojiSuggest`
- 翻译：`Translate`、`TranslateTarget`、`TranslateFormal`、`TranslateOneShot`、`TranslateLocal`、`TranslateIdleMinutes`、`TranslateBaseUrl`、`TranslateModel`
- 更新/外观：`CheckUpdate`、`BetaUpdates`、`SettingsTheme`、`SettingsAccent`

**不同步（本机）**

- 路径：`Lexicon`、`TranslateLocalModel`、`TranslateLlamaServer`
- 快捷键：`VoiceKey`、`EmojiKey`、`ToggleKey`、`TranslateModeKey`（跨平台/键盘布局不同，同步容易把按键搞坏）
- 设备/网络：`ClipboardSync`、`ClipboardSyncLan`、`ClipboardSyncRelayUrl`、`ClipboardSyncDeviceName`、`ClipboardSyncPaste`
- 隐私/行为：`TypingStats`、`DeveloperMode`
- 秘密：翻译 API Key（`translate.key`）不在 conf 里；WebDAV 密码/同步密钥也不在。永远不同步。

说明：

- 某端没有的键（比如 `CandidateFontSize` 只在 macOS/Windows）在那一端忽略；不因为云端有就写进去。
- 新增设置项时必须在 spec 里写 `sync`；CI 检查每个键都有。
- 用户以后想调整范围，只改 spec + 测试。

### 12. 临时目录、原子安装与运行中覆盖

#### 12.1 `sync_tmp`

- 位置：数据目录下的 `sync_tmp/`，权限 0700。
- 每次运行一个子目录：`sync_tmp/<类别>-<pid>-<时间>/`，里面有 `downloads/`、`merged/`、`previous/`。
- 成功：删除本次运行目录（`previous/` 留下最近一次成功的旧文件副本，供用户手动回滚；下次成功时替换）。
- 失败：删除 `merged/` 里的明文；保留 `downloads/`（密文）和一份不含量数据的错误日志；下次运行开始时清理超过 1 天的残留。
- 应用不扫描、不读取 `sync_tmp/`；诊断信息导出不包含它。

#### 12.2 原子安装

- 合并结果先写 `sync_tmp/.../merged/`，校验通过后用现有 `core/src/fsutil.rs::write_atomic` 逐个安装到数据目录。
- `write_atomic` 在目标目录写临时文件、`fsync`、改名；中途失败不会留下半截文件。
- 三个文件不是一次事务：如果安装到一半失败，已经安装的文件是完整的新版本，没安装的是旧版本。因为合并结果对每个文件都是“旧数据的超集/较新版本”，下一次同步会继续合并，不会丢；界面报告部分成功。
- 安装前把旧文件复制到 `previous/`，用户可手动恢复。

#### 12.3 运行中的输入法覆盖问题

这是必须处理的正确性问题：

- Windows：每个应用进程一个引擎，现有 `engine_host.cpp` 在存盘前检查 `user.tsv`/`history.tsv` 的修改时间，变了就先 `load` 合并再写。同步写入后，各进程下次存盘会合并，不会覆盖。
- Linux：`fcitx5-addon` 目前只在引擎创建时读 `user.tsv`/`history.tsv`；正在运行的引擎保存时可能用旧内存覆盖刚同步的文件。**需要补一个和 Windows 相同的小机制**：存盘前检查文件修改时间，变了就先 `wowtype_engine_load_history` / `wowtype_engine_load_user_dict`（这两个 load 本身是合并语义），再保存。改动只在保存路径，不动输入流程。
- macOS：`AppState.swift` 也只在启动时 `loadUserDict` / `loadHistory`；同样在存盘前检查修改时间，变了先 load 再 save。

这个机制不提供热重载：候选仍然用旧内存，直到用户重启输入法。它只保证同步结果不会被运行中的进程覆盖掉。用户已接受“重启后生效”。

自定义词：输入法只读、不写（设置界面写 `custom.tsv`）。同步时如果设置界面正开着自定义词页，先让界面保存/重新加载，避免它用旧内容覆盖。设置界面在“同步”页执行操作前刷新一次数据。

配置：下载写 `wowtype.conf` 后，设置界面应重新读文件刷新控件；如果设置窗口开着，提示用户关闭或自动重载，避免窗口里的旧值在下次保存时覆盖。

### 13. 项目结构与改动面

尽量让同步独立于输入引擎：

| 位置 | 改动 |
|---|---|
| `sync/src/webdav.rs`（新） | WebDAV 客户端：curl、PROPFIND 解析、GET/PUT/MKCOL/DELETE/MOVE、认证、ETag 缓存、错误映射 |
| `sync/src/keytext.rs`（新，或 `crypto.rs` 扩展） | Crockford Base32 编解码 + 校验字符；同步密钥生成 |
| `sync/src/crypto.rs` | 不加新算法，复用 `seal_with` / `open_with` / `derive` |
| `core/src/datasync/`（新） | 快照结构、合并、`custom`/`settings` 解析与序列化、临时目录、原子安装、CLI 子命令 |
| `core/src/learn.rs` | 把 `load_history_with` 的解析部分抽成可复用的“从行读入”函数（不改语义） |
| `core/src/lexicon.rs` | 暴露用户词/自定义词的解析、序列化辅助（如果现在没有公开） |
| `core/src/bin/sync.rs` | 识别 `webdav-*` 子命令，交给 `wowtype_core::datasync`；其余仍交给 `wowtype_sync::cli` |
| `spec/config.json` | 每个设置项加 `sync` |
| `settings/wowtype-config` | 新“同步”页：WebDAV 地址/用户名/密码、密钥显示/输入、测试连接、三个按钮、整理按钮、状态 |
| `macos/Sources/App/SettingsSync.swift`、设置窗口 | 同上（macOS 版） |
| `windows/src/settings/settings_app.cpp` | 同上（Windows 版） |
| 三端启动/定时路径 | 启动时按 `next_due_ms` 补一次；30 分钟轮询调用 `webdav-dict-sync --periodic`。Linux 插件线程、macOS `AppState` 定时器、Windows 单例代理 `--sync-agent` 负责；`--periodic` 没到点直接退出 |
| 三端保存路径 | Linux/macOS 补“文件变了先合并再存”；Windows 已有 |
| `docs/SYNC.md`、`docs/CONFIG.md`、`README.md` | 使用说明、数据文件、设置项、隐私说明 |

**打包/分发（新增，这是“不加新 ABI”的代价）**

现在只有 Linux 安装 `wowtype-sync`；macOS 的 `WowType.app` 和 Windows 安装包都没有这个命令行。要做 WebDAV 同步，必须把 `wowtype-sync` 作为辅助程序发出去：

- **macOS**：`macos/build.sh` 额外构建 `wowtype-sync`（`wowtype-core` 的 `sync` feature），两个架构 lipo，放进 `WowType.app/Contents/Helpers/wowtype-sync`，随 app 一起签名。输入法进程和设置窗口用 `Bundle.main.path(forAuxiliaryExecutable:)` 找它；找不到时设置页显示“这个安装包没有同步工具”。
- **Windows**：构建 `wowtype-sync.exe`，随 `wowtype.dll`、`wowtype-settings.exe` 一起放进 `%ProgramFiles%\WowType`。要改 `windows/package.sh` 和 `windows/installer/wowtype.iss` 的文件白名单/`[Files]`；设置窗口和引擎按“和自己同一个目录”找它，不依赖 PATH。升级/卸载时一起处理。
- **Linux**：现有 deb/rpm/Arch/Nix 已经装 `wowtype-sync`，不用改。

不做这条就得新增 C ABI 让外壳直接调同步逻辑，那会动输入法进程和 `core/src/sync_ffi.rs`，比多发一个辅助程序影响更大。所以选“打包辅助程序”。

**不需要改**：

- 输入会话、候选、排序、词库加载的主路径；
- 现有剪贴板同步（独立功能、独立密钥）；
- C ABI（`docs/ABI.md`）——同步全部在 `wowtype-sync` 命令行里，输入法进程不新增 FFI。这是“对项目结构影响小”的关键。

### 14. 设置界面与交互

“同步”页（三端同样的结构）：

1. **WebDAV**
   - 地址（默认 `https://`）
   - 用户名
   - 密码 / 应用密码（掩码）
   - [测试连接] → 成功显示服务器类型/可写；失败给具体原因
   - 地址是 `http://` 时显示黄色警告；高级选项“接受自签名证书”默认关。
2. **同步密钥**
   - 已配置时显示掩码；[显示] / [复制]
   - [生成新密钥]（危险操作，确认后旧云端数据不可解）
   - 另一台设备：[输入密钥]（粘贴即可，自动去空格/连字符）
   - 说明文字：密钥丢了云端数据无法恢复；不要发给别人；和剪贴板配对不是同一把钥匙。
3. **词库与输入习惯**
   - 状态：上次同步时间、云端设备数、本机快照大小、最近错误
   - [同步词库]（双向）
   - [整理云端数据]（维护；确认框；可以勾选 dict/config）
4. **配置**
   - [上传配置] / [下载配置]
   - 状态：上次上传/下载时间、云端配置设备数
   - 下载前如有本地未上传修改，弹确认：先上传 / 覆盖 / 取消
5. **自动同步**
   - 开关：自动同步词库（启动时补一次 + 每 12 小时；默认开，配置好之后）
   - 显示上次同步、下次自动同步时间；失败时显示下一次重试时间
6. 所有操作完成后显示“重启输入法后生效”；配置下载会列出改动的键。

按钮的调用方式复用现有配对的做法：设置界面调 `wowtype-sync`，读它最后一行/JSON；不把逻辑放进 Python/Swift/C++。

### 15. 隐私与安全

- 云端只有密文；服务商知道设备数量、文件名、大小、时间，不知道词和设置。
- 同步密钥、WebDAV 密码 0600；不进 `wowtype.conf`、不进日志、不进“诊断信息”、不进命令行参数。
- HTTP 允许但明确警告：WebDAV 密码会明文经过网络；内容仍是密文。
- `sync_tmp` 0700；失败时清掉明文合并结果。
- 备份目录里的快照同样是密文；密钥丢失则备份也打不开。
- 不把同步内容发给任何第三方；`curl` 只连用户填的 WebDAV 地址。
- 建议用户用应用密码，不用主密码；支持 2FA 的服务用应用密码。

### 16. 测试

#### 单元

- Crockford Base32：编码/解码/校验字符/大小写/`I/L/O` 映射/错误输入。
- 快照：序列化→反序列化；版本不支持；超大解压；未知 kind。
- 加密：正确密钥、错误密钥、篡改密文、AAD 不符、主密钥检查。
- 合并：
  - history 的 w/p/n/f/e 各自规则；
  - `apply_forgotten` 对词、搭配、新词、英文的作用；
  - user 词 max freq、拼音冲突、删除墓碑；
  - custom 的新增/修改/删除/顺序；
  - settings 的 LWW、`null` 删除、时间相同 tie-break。
- 配置读写：`spec/config.json` 的 `readRules.cases` 全部通过；写回保留注释、`[分组]`、未知键；只改顶层。
- WebDAV PROPFIND 解析：不同命名空间前缀、`W/` ETag、缺失 ETag、HTML 错误页。
- 路径拼接：末尾斜杠、`..` 拒绝、ASCII 文件名。

#### 集成（假 WebDAV 服务器）

写一个测试用的最小 WebDAV 服务器（Rust `std::net` 或 Node，和 relay 测试类似），支持：

- Basic 认证；可选 Digest（如果实现）。
- PROPFIND Depth:1、GET、PUT、MKCOL、DELETE；MOVE 可开关。
- ETag 模式：强 ETag / 弱 ETag / 无 ETag；`If-None-Match: *` 可开关。
- 错误注入：401、403、404、405、412、507、重定向、返回 HTML。
- 慢响应/超时。

用例：

- 设备 A 先同步（上传）；设备 B 用同一个密钥同步（下载 + 合并 + 上传）；两边本地文件一致。
- 三台设备各学不同的词，依次同步，最后并集；删词墓碑传播，旧设备不复活。
- 配置：A 改 PageSize 上传；B 下载得到；B 改 Fuzzy 上传；A 下载合并，两边都保留。
- 整理：多设备快照 → master；旧快照进备份；普通同步不再读备份；30 天清理/20 个上限。
- 租约：两个整理并发，一个被拒绝；过期租约可接管。
- 密钥错误：所有操作中止，本地文件不动。
- 坏快照：跳过并警告，其他快照仍合并。
- 中途失败：本地文件保持旧版本或完整新版本，没有半截文件；`sync_tmp` 不残留明文。
- 没有 ETag 的服务器也能工作（每次 GET）。
- `MOVE` 不支持时整理能回退完成。
- HTTP 地址能工作；TLS 证书错误给出正确提示。
- 本机数据文件丢了、`webdav.json`/`webdav.key` 还在：同步能把自己的云端快照合并回来，不上传空数据。
- 没有 `custom_baseline` 的第一次同步：本机旧词不压过云端墓碑/新词；本机独有的词保留。
- 本机锁：两个同步同时启动，一个成功、一个报“正在进行”；`webdav.json` 的基线不会被互相覆盖。
- 定时：`next_due_ms` 未到 → `--periodic` 立即退出、不拉网络；到点 → 同步并更新 `next_due_ms`；模拟睡眠错过时间点 → 唤醒后只补一次；手动同步忽略 `next_due_ms`。
- 失败退避：30 分钟 → 1 小时 → 2 小时 → 4 小时 → 最多 12 小时；成功一次清零。
- 抖动：`next_due_ms` 的随机偏移在 0–30 分钟。
- 启动补同步：距上次成功 < 12 小时 → 跳过；≥ 12 小时或从未同步 → 跑一次。
- Windows 单例代理：多个应用进程只起一个定时器，不会每个进程各跑一遍。
- 生成新密钥：keycheck 更新；旧快照被跳过并警告；其他设备报“同步密钥不对”。

#### 跨端

- Linux/macOS/Windows CI 各跑一遍 CLI 集成测试（curl 三端都有）。
- 设置界面契约测试：新页面调用的 CLI 参数正确；密钥/密码不回显到日志。
- 启动/定时同步：配置存在时按 `next_due_ms` 尝试；不存在时定时器空转或退出，不打扰。
- 运行中覆盖：模拟“同步写入后引擎保存”，验证 Linux/macOS 的合并-再保存不丢同步数据。

### 17. 兼容与发布

- 默认关闭：不配置 WebDAV 就不联网、不建云目录、不影响现有行为。
- 快照格式和云路径带 `v1`；以后格式升级可以并存/迁移。
- 现有 `user.tsv`、`history.tsv`、`custom.tsv`、`wowtype.conf` 格式不变；同步只读写这些标准文件。
- 剪贴板同步不受影响；两者可以同时用，密钥独立。
- 文档更新：`docs/SYNC.md` 加“词库、习惯和设置同步”；`docs/CONFIG.md` 加 `webdav.*`、`sync_tmp/`、设置同步范围；`README.md` 特性列表加一条。
- 版本迁移：老版本看到 `webdav.json`/`sync_tmp` 不认识，不影响启动；新版本读到旧数据文件按现有格式解析。

### 18. 留给实现者的决定

- 设置界面具体布局/文案。
- 是否引入 `flate2` 做压缩（建议引入；不引入则快照更大，坚果云流量更高）。
- 是否实现“接受自签名证书”高级选项（建议实现，默认关）。
- 是否加 `webdav-restore-backup` 命令行（v1 可不做，文档写手动恢复）。
- 假 WebDAV 服务器用 Rust 还是 Node（建议 Rust，跟 `cargo test -p wowtype-sync` 一起跑）。
- 配置下载冲突的具体交互（建议：默认中止 + 三个选项，见 §9.3）。
- 启动同步是否在引擎加载前等待（建议不等待；后台跑，下次启动生效）。
- 定时周期 v1 固定 12 小时，不做用户可调；以后需要时在 `webdav.json` 加 `period_hours`。

### 19. 附录

#### A. `wowtype-sync` 新增子命令

```text
wowtype-sync webdav-status   --state <webdav.json>
wowtype-sync webdav-set      --state <webdav.json> --url <url> --user <user> [--pass-file <file>] [--insecure]
wowtype-sync webdav-key      --state <webdav.json> [--generate | --import-file <file> | --show]
wowtype-sync webdav-test     --state <webdav.json>
wowtype-sync webdav-dict-sync    --state <webdav.json> --data-dir <dir> --conf <file> [--startup] [--periodic] [--force]
wowtype-sync webdav-config-up    --state <webdav.json> --conf <file>
wowtype-sync webdav-config-down  --state <webdav.json> --conf <file> [--force]
wowtype-sync webdav-compact      --state <webdav.json> --data-dir <dir> --conf <file> --category dict|config|all
wowtype-sync webdav-reset        --state <webdav.json> --yes    # 删除 wowtype-sync/v1/ 下本功能的文件（危险，文档里提供，v1 设置界面不做）
```

- 输出和现有 CLI 一样：最后一行给人看的结果（`ok` / `error …`）或一行 JSON；设置界面解析。
- 密钥/密码不通过命令行参数传；用 `--pass-file` 或读 `webdav.pass`。`--import-file` 用于导入密钥文件。
- `--startup`：静默、短超时（例如 60 秒），距上次成功 ≥ 12 小时才同步；结果写 `webdav-status.json`。
- `--periodic`：定时器每 30 分钟调用；`now < next_due_ms` 时立即退出，不建临时目录、不发网络请求。
- `--force`：忽略 `next_due_ms`，手动“同步词库”按钮用。

#### B. `webdav.json` 示例

```json
{
  "version": 1,
  "url": "https://dav.example.com/remote.php/dav/files/me/",
  "username": "me",
  "device_id": "0123456789abcdef",
  "device_name": "书房的电脑",
  "auto_sync": true,
  "period_hours": 12,
  "next_due_ms": 1765343200000,
  "last_attempt_ms": 1765300000000,
  "last_success_ms": 1765300000000,
  "failures": 0,
  "insecure_tls": false,
  "last_sync": {"dict": 1765300000000, "config_up": 1765290000000, "config_down": 1765280000000},
  "etags": {"dict/devices/abcdef0123456789.wts": "\"5f2c...\""},
  "config_baseline": {
    "PageSize": {"value": "9", "updated_ms": 1765290000000, "device_id": "0123456789abcdef"}
  },
  "custom_baseline": [
    {"code": "mail", "word": "hello@example.com", "freq": 5000000.0,
     "order": 1.0, "updated_ms": 1765290000000, "deleted_ms": null,
     "device_id": "0123456789abcdef"},
    {"code": "old", "word": "已经删掉的词", "freq": 5000000.0,
     "order": 2.0, "updated_ms": 1765295000000, "deleted_ms": 1765295000000,
     "device_id": "0123456789abcdef"}
  ]
}
```

#### C. 与现有 `sync/` 的关系

- 复用：`crypto` 的 `seal_with` / `open_with` / `derive` / `random` / hex；`store` 的 0600 文件写入习惯；`cli` 的“设置界面调命令行”模式；`relay` 的 curl 子进程模式。
- 不复用：`lan`、`relay`、`pairing`、`service`。数据同步不需要局域网发现、长轮询或配对码。
- `sync.json` 和 `webdav.json` 独立；剪贴板配对和 WebDAV 数据同步互不影响。

### 20. 删除墓碑的决定

**已定：方案 A——沿用 180 天 / 2000 条。**

- 同步直接复用现有 `history.tsv` 的 `f` 行规则，不新增快照字段。
- 已知限制：一台设备超过 180 天没同步，或者之后又忘了 2000 多个词，它本地 `user.tsv` 里仍可能有那个词；下次同步会把它带回来。文档和使用说明写“建议至少每半年同步一次”。
- B（快照里加 2 年同步墓碑）和 C（永不过期）留作以后升级：需要时给快照加 `deleted_words` 列表并升 `version`，现有 v1 快照仍可读。

这样 v1 的数据模型和现有 `history.tsv` 完全一致，改动最小。
