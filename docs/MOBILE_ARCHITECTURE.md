# WowType 全平台架构演进与移动端扩展技术方案

> **适用范围**：Windows / macOS / Linux（桌面三端）+ Android / iOS / HarmonyOS NEXT（移动三端）  
> **基准版本**：`wowtype-core 0.7.18` / C ABI `1.20`  
> **制定日期**：2026-12-26  
> **核心策略**：保留 `wowtype-core` 解码底座与桌面三端成果，采用**渐进式模块化重构**完成移动端核心解耦与内存治理，并为移动三端构建原生输入法外壳。

---

## 1. 背景与目标

WowType 当前已通过将输入会话状态机下沉至 Rust 核心（`core/src/session.rs`，C ABI `1.20`），实现了 Linux（fcitx5）、macOS（IMK）与 Windows（TSF）三端桌面外壳共享同一套输入行为。

本方案旨在评估并设计将 WowType 扩展为**六端全平台输入法**的详细技术路径，达成以下工程目标：

1. **核心资产最大化复用**：拼音/双拼/五笔解码、词库快照、语言模型、模糊音、自动学习、Emoji/符号检索、离线语音推理与端到端加密剪贴板同步在六端共用同一套 Rust 代码。
2. **零破坏桌面端**：所有 ABI 扩展严格遵守 `docs/ABI.md` 的向后兼容规则（仅末尾追加字段并由 `size` 标识），不破坏现有 Linux/macOS/Windows 外壳构建与测试。
3. **跨过移动端硬性红线**：
   - **iOS 内存红线**：键盘扩展进程（`UIInputViewController`）常驻脏页稳定控制在 **30–40 MB** 以内，避免触发 Jetsam 强杀（通常 48–66 MB）。
   - **沙盒进程限制**：彻底消除核心层对外部子进程（`curl`、`llama-server`）及桌面环境变量的强依赖。
   - **移动端输入体验**：补齐九宫格（T9）、26 键触控空间纠错、流式候选栏与无拼音联想预测能力。

---

## 2. 现状基线与复用评估

### 2.1 代码分层复用矩阵

| 模块 | 当前路径 | 复用度 | 移动端改造要点 |
|---|---|---|---|
| **核心引擎与会话** | `core/`（`rlib/cdylib/staticlib`） | **85%+** | 去除 `curl`/`llama-server` 强耦合；`WordLm`/`Nnlm` 改为 `mmap`；新增 T9、触控空间纠错与移动端会话事件。 |
| **离线语音引擎** | `voice/`（`wtlocal`） | **75%** | 纯 Rust 推理已验证 ARM64 NEON；移动端关闭 `capture` 特性（去除 `cpal` 依赖），改为接收宿主传入的 16kHz PCM 帧。 |
| **跨设备剪贴板** | `sync/`（`wowtype-sync`） | **80%** | SPAKE2 配对与 XChaCha20-Poly1305 为纯 Rust；`sync/src/relay.rs` 中的 `Command::new("curl")` 需替换为宿主 HTTP 回调或纯 Rust HTTP 客户端。 |
| **桌面端外壳** | `fcitx5-addon/`、`macos/`、`windows/` | **保持独立** | 继续维护，零破坏；其中 `macos/CWowtype/` 的 Swift C-ABI 桥接层可直接复用至 iOS。 |

### 2.2 现有性能与内存实测基线（引自 `docs/ENGINE.md`）

| 场景（雾凇全量词库，约 55–93 万词） | 文件体积 | 峰值 RSS | 载入耗时 | 移动端评估 |
|---|---|---|---|---|
| 仅词库快照（`lexstore.rs`，Unix `mmap`） | 75 MB | 78 MB | 18–22 ms | Android/鸿蒙可用；iOS 需精简词库档位 |
| 首次冷启动（读 TSV 建快照） | — | 176 MB | 2.4 s | **严禁在移动端键盘扩展进程执行** |
| 词库 + `words.lm` + 英文词表 | +38 MB | 124 MB | +32 ms | `WordLm` 当前走 `Vec` 堆加载，必须 `mmap` 化 |
| 全开 + `nnlm.bin`（含缓存 `CACHE_CAP=6000`） | +8.6 MB | 148 MB+ | — | `Nnlm` 权重与缓存（满载 ~42 MB）均在堆上，iOS 必崩 |
| 万象词库全开 + `nnlm.bin` | 132 MB+ | 204 MB | 32 ms | 仅适合桌面端与高内存 Android/鸿蒙可选包 |

---

## 3. 目标六端统一架构（Monorepo 分层）

建议在现有仓库内按 Cargo Workspace 逐步演进，不另开仓库，避免核心算法与词库逻辑分叉：

```text
WowType/
├── Cargo.toml                  # Workspace 根配置，按桌面/移动 profile 隔离特性
├── core/                       # 核心引擎 + 会话 + C ABI（保持路径兼容，内部模块化拆分）
│   ├── src/
│   │   ├── lexstore.rs         # 统一只读 mmap 容器 Blob / Arr<T>（扩展供 wordlm/nnlm 复用）
│   │   ├── t9.rs               # [新增] 九宫格数字序列解码与拼音切分栏
│   │   ├── spatial.rs          # [新增] 触控坐标空间纠错概率模型
│   │   ├── predict.rs          # [新增] 无拼音上下文联想预测（基于 WordLm + learn）
│   │   ├── net_backend.rs      # [新增] 平台无关 HTTP 回调抽象（替代硬编码 curl）
│   │   └── session_mobile.rs   # [新增] 移动端触控会话事件处理与流式候选分页
│   └── include/wowtype_core.h  # C ABI 1.21+（桌面三端 + iOS 直接使用）
├── bindings/                   # [新增] 移动端跨语言绑定胶水层
│   ├── android-jni/            # JNI / UniFFI 封装，输出 libwowtype_android.so
│   ├── ios-xcframework/        # 复用 macos/CWowtype 的 modulemap + xcframework 构建脚本
│   └── ohos-napi/              # HarmonyOS Node-API（ohos-rs / napi-ohos）封装
├── voice/                      # 离线 ASR 推理（新增流式 PCM 喂入接口）
├── sync/                       # 跨设备剪贴板（HTTP 中转走 net_backend 抽象）
├── fcitx5-addon/               # Linux 桌面外壳（保留）
├── macos/                      # macOS 桌面外壳（保留）
├── windows/                    # Windows 桌面外壳（保留）
└── mobile/                     # [新增] 移动三端原生工程（均采用“容器主 App + 键盘扩展”双形态）
    ├── android/                # Kotlin + InputMethodService + 自绘软键盘 + Compose 设置页
    ├── ios/                    # Swift + UIInputViewController + SwiftUI 容器 App + App Groups
    └── harmonyos/              # ArkTS + InputMethodExtensionAbility + ArkUI 软键盘
```

### 3.1 Cargo Feature 矩阵设计

通过 Cargo features 精确控制不同平台的二进制体积与系统依赖：

| Feature | 桌面默认 (`default`) | Android / 鸿蒙 (`mobile`) | iOS 扩展 (`ios-ext`) | 说明 |
|---|---|---|---|---|
| `desktop-subproc` | ✅ | ❌ | ❌ | 启用 `curl` 子进程（`translate.rs`/`relay.rs`）与 `llama-server` 进程管理（`llama.rs`） |
| `voice` | ✅ | ✅（可选） | ❌（放主 App） | 离线语音识别推理内核 |
| `voice-capture` | ✅ | ❌ | ❌ | `cpal` 桌面麦克风采集（移动端统一由原生层采集 PCM） |
| `sync` | ✅ | ✅ | ✅（需 Full Access） | 端到端加密剪贴板协议 |
| `nnlm` | ✅ | ✅（可配置关闭） | 🟡（仅 mmap + 小缓存/按机型关闭） | 3 层 GPT-2 整句重排模型 |
| `mobile-input` | ❌（可选开） | ✅ | ✅ | 启用九宫格（T9）、触控空间纠错与联想预测 |

### 3.2 移动端“容器主 App + 键盘扩展”双进程架构

桌面端（如 macOS/Windows）已采用“输入法进程 + 独立设置进程”分离模式，移动端需进一步强化职责边界：

- **容器主 App（Container App）**：
  - 负责首次初始化与词库下载、**将 TSV 预编译为只读二进制快照**（绝对不在键盘扩展里编译 TSV）。
  - 负责设置界面（复用 `spec/config.json` 跨端配置契约）、自定义词管理、打字统计、语音模型下载、跨设备剪贴板配对。
  - **iOS 专属职责**：承载麦克风录音与离线 ASR 推理（通过 URL Scheme / 共享容器回传识别文本给键盘扩展）。
- **键盘扩展进程（IME Extension / Service）**：
  - 启动时以只读 `mmap` 打开共享目录中的词库快照与语言模型快照，实现 **<30 ms 冷启动**。
  - 仅在内存中维护轻量会话状态（`WowtypeSession`）与增量用户学习记录，周期性落盘合并（沿用 `docs/ENGINE.md` 中为 Windows 多进程已实现的 `user.tsv` / `history.tsv` 合并与 `f` 行遗忘时间戳机制）。

---

## 4. 核心层（`core` / `voice` / `sync`）五大改造方案

### 4.1 内存瘦身与全量零拷贝 `mmap`（攻坚 iOS 内存红线）

#### (1) 将 `WordLm` 改造为 `WTLM` v2 零拷贝映射格式
- **现状痛点**：`core/src/wordlm.rs` 当前 `WordLm::parse` 逐段读取文件并在堆上构造 `slots`、`word_bytes`、`word_end`、`backoff`、`starts`、`curs`、`scores` 七个 `Vec`，导致 38 MB 文件常驻约 43 MB 脏页内存。
- **改造方案**：
  1. 将 `core/src/lexstore.rs` 中的 `Blob` 与 `Arr<T>` 抽离为公共模块 `core/src/mmap_store.rs`。
  2. 定义 `WTLM` 格式版本 `VERSION = 2`（兼容读取 v1）：由 `wowtype-lmbuild` 在离线构建阶段直接把开放寻址表 `slots`、`word_end`、`backoff`、`starts`、`curs`、`scores` 按 8 字节对齐落盘，并在头部写入节偏移表与 CRC32/FNV 校验和。
  3. 运行时 `WordLm::open_mapped(path)` 直接通过 `mmap(PROT_READ, MAP_PRIVATE)` 映射到进程地址空间，零堆分配、零解析耗时（载入耗时从 ~32 ms 降至 <1 ms），系统在内存紧张时可直接换出只读文件页而不计入不可回收脏页。

#### (2) `Nnlm` 原地映射与缓存可配置化
- **现状痛点**：`core/src/nnlm.rs` 将全部权重转为 `Vec<f32>` 存入堆中（`Layer` 含 12 个 `Vec<f32>`），且 `CACHE_CAP` 硬编码为 `6000`（满载 ~42 MB 脏页）。
- **改造方案**：
  1. `WTNN` 格式升级至 v2：权重区按 8 字节对齐存储 `f16`（或 `i8` 逐通道量化），推理时按需解量化寄存器计算，权重直接指向 `mmap` 的 `Arr<u16>` / `Arr<i8>`，体积保持 8.6 MB（`i8` 可进一步压至 ~4.5 MB）且不占堆内存。
  2. `Nnlm` 新增构造函数参数 `cache_cap: usize`：桌面端维持 `6000`，Android/鸿蒙默认 `1000`（~7 MB），iOS 扩展默认 `256`（~1.8 MB）或根据可用内存动态禁用 NNLM。

#### (3) 词库分级档位与内存预算表
在 `scripts/make-data.sh` 中新增移动端构建目标，生成三级数据包：

| 数据档位 | 目标平台 | 词条规模 | 词库快照 | `words.lm` (mmap) | `nnlm.bin` (mmap) | 预期脏页 RSS |
|---|---|---|---|---|---|---|
| **Desktop Full** | Win / macOS / Linux | 55–93 万词（雾凇/万象） | 75–132 MB | 38 MB（400 万搭配） | 8.6 MB（缓存 6000） | 124–204 MB |
| **Mobile Standard** | Android / 鸿蒙 | ~25 万高频词 + 完整单字 | ~28 MB | ~14 MB（100 万搭配） | 8.6 MB（缓存 1000） | **25–45 MB** |
| **iOS Lite** | iOS 键盘扩展 | ~12 万核心词 + 完整单字 | ~14 MB | ~8 MB（50 万搭配） | 默认关闭 / 可选 4.5 MB | **15–28 MB**（安全远低于 Jetsam 红线） |

> 注：经 `docs/DATA.md` 实测，100 万搭配（14.4 MB）的 `words.lm` 相比 400 万搭配（38.5 MB）在中低频词 top1 上几乎无损（89.9% vs 84.8%），长句仅微降，极适合移动端。

---

### 4.2 去子进程化与沙盒目录注入

#### (1) 网络传输层抽象
- **互译模块**：`core/src/session_ffi.rs`（ABI 1.10）已经定义了 `WowtypeTranslateBackend`（包含 `start`、`cancel`、`poll`、`tag` 四个 C 函数指针）。移动端外壳直接实现该结构体，调用系统原生网络栈（Android `OkHttp` SSE、iOS `URLSession` `bytes(for:)`、鸿蒙 `@ohos.net.http` 流式回调）即可完成流式互译，无需任何 `curl` 依赖。
- **跨设备剪贴板中转（`sync/src/relay.rs`）**：抽离 `RelayHttpTransport` trait：
  - 桌面端保留 `CurlTransport`（受 `#[cfg(feature = "desktop-subproc")]` 控制）；
  - 移动端提供 `CAbiHttpTransport` 回调（由宿主执行 HTTP POST/GET），或按需开启轻量纯 Rust HTTP 客户端（如 `ureq` + `rustls`）。
- **本地大模型（`core/src/llama.rs`）**：整体归入 `#[cfg(feature = "desktop-subproc")]`，移动端不编译子进程管理代码。

#### (2) 显式目录注入（改造 `core/src/platform.rs`）
移动端沙盒无标准 `$HOME` / `$XDG_CACHE_HOME`。在 C ABI 中新增引擎初始化配置结构体 `WowtypeEnginePaths`（带 `size` 字段），由外壳在启动时显式传入：
- `readonly_data_dir`：随包或主 App 共享容器中的只读快照目录（`lexicon.snap`、`words.lm`、`s2t.tsv`、`wubi86.tsv`）。
- `writable_user_dir`：可写用户数据目录（`user.tsv`、`history.tsv`、`custom.tsv`、`emoji-recent.txt`、`wowtype.conf`）。
- `cache_dir`：临时缓存目录。

---

### 4.3 移动端专属输入能力设计

#### (1) 九宫格（T9）解码器（`core/src/t9.rs` + `graph.rs`）
- **键位映射**：`2=[a,b,c]`、`3=[d,e,f]`、`4=[g,h,i]`、`5=[j,k,l]`、`6=[m,n,o]`、`7=[p,q,r,s]`、`8=[t,u,v]`、`9=[w,x,y,z]`，`1` 为分词符（等价于全拼隔音符 `'`）。
- **数据结构与算法**：
  1. 预构建静态编译期表 `T9_SYLLABLE_TABLE: &[(&str, &[Syllable])]`：将全拼约 410 个合法音节映射到对应的数字串（如 `"64"` → `[ni, mi, mh...]` 过滤后为 `[ni, mi, oi? -> 仅合法音节 ni, mi]`，`"426"` → `[hao, han, gan, gao, ian...]`）。
  2. 在 `graph.rs` 中新增 `SyllableGraph::build_t9(digits: &str, locked_prefix: &[Syllable], opts: GraphOptions)`：
     - 从每个数字位置向后匹配 1–6 位数字，查 `T9_SYLLABLE_TABLE` 生成 `EdgeKind::Full` 边；
     - 尾部未成完整音节的数字串匹配合法音节前缀生成补全边；
     - 支持**左侧拼音筛选栏**：返回当前未锁定位置的所有合法候选音节列表（按词频/搭配权重排序，如输入 `64426` 时左侧栏列出 `ni / mi / ...`），用户点击左侧某音节后将其加入 `locked_prefix`，锁定该段音节并重算束搜索。
  3. 后续束搜索（`beam.rs`）、语言模型打分（`wordlm.rs`）、自动学习（`learn.rs`）**100% 复用现有管线**。

#### (2) 26 键触控空间纠错（`core/src/spatial.rs`）
- **现有局限**：`graph.rs` 当前 `Edge` 仅有离散布尔值 `typo: bool` 与 `swap: bool`，所有错键统一扣除固定 `typo_cost`（8.0）。
- **扩展方案**：
  1. 在 `Edge` 结构体中新增 `pub spatial_cost: f32`（实体键盘输入时恒为 `0.0`，不改变桌面端任何排序结果）。
  2. 移动端每次触控按键传入一个 `WowtypeTouchKey`：包含主命中字母及最多 4 个相邻候选字母及其归一化负对数概率（由外壳根据触控点 `(x, y)` 到各键中心的二维高斯距离计算，或直接传 `(x, y)` 与当前键盘布局几何参数交由 `spatial.rs` 计算）。
  3. 建图时允许音节匹配每步的 Top-K 概率字母，累计每字母的 `spatial_cost` 传入 `beam.rs` 路径总代价，实现“按偏一点扣小分、按偏很远扣大分”的连续纠错效果。

#### (3) 无拼音上下文联想预测（`core/src/predict.rs`）
- 触发时机：用户上屏一个词/句后，编辑区为空（`preedit == ""`）且光标前存在中文文本 `prev_text`。
- 实现逻辑：
  1. 优先查询 `learn.rs` 中的用户个人高频后继搭配（`context_bigram`）；
  2. 其次在 `WordLm` 的 CSR 结构中，根据 `prev_word` 的 ID 直接二分/线性扫描 `starts[id]..starts[id+1]`，按 `scores` 降序取出 Top-N 高分后继词；
  3. 返回联想候选列表，点击后直接上屏并继续链式联想。

---

### 4.4 C ABI 演进设计（ABI `1.20` → `1.21`）

严格遵循 `docs/ABI.md` 的向后兼容规范，不修改任何现有函数签名，仅新增结构体末尾字段与增量函数：

```c
/* ---- ABI 1.21 移动端扩展 ---- */

/* 1. 显式路径与内存档位初始化（替代依赖环境变量的 wowtype_engine_new） */
typedef struct {
    uint32_t    size;
    const char *readonly_data_dir;   /* 只读快照与模型目录 */
    const char *writable_user_dir;   /* 用户词库、历史、配置目录 */
    const char *cache_dir;           /* 可选缓存目录 */
    uint32_t    memory_profile;      /* 0=Desktop, 1=MobileStandard, 2=IosLite */
    uint32_t    nnlm_cache_cap;      /* 0 表示按 memory_profile 取默认值 */
} WowtypeEngineConfig;

WowtypeEngineHandle *wowtype_engine_new_with_config(const WowtypeEngineConfig *cfg);

/* 2. 触控按键事件（支持 26 键空间概率与九宫格数字键） */
typedef struct {
    uint32_t size;
    uint32_t input_mode;             /* 0=QWERTY26, 1=T9_9KEY, 2=SHUANGPIN */
    uint8_t  primary_char;           /* 主命中 ASCII（26键为 'a'-'z'，九宫格为 '2'-'9'） */
    uint8_t  alt_count;              /* 空间纠错备选字母数（0..4） */
    uint8_t  alt_chars[4];           /* 备选字母 ASCII */
    float    alt_costs[4];           /* 相对主按键的负对数概率代价（>=0） */
    uint32_t prev_char;              /* 光标前字符 */
    uint32_t next_char;              /* 光标后字符 */
    uint64_t time_ms;
} WowtypeTouchKey;

const WowtypeFrame *wowtype_session_touch_key(WowtypeSession *s, const WowtypeTouchKey *key);

/* 3. 九宫格左侧拼音切分栏查询与锁定 */
size_t      wowtype_session_t9_syllable_count(const WowtypeSession *s);
const char *wowtype_session_t9_syllable(const WowtypeSession *s, size_t index);
const WowtypeFrame *wowtype_session_t9_lock_syllable(WowtypeSession *s, size_t index);

/* 4. 移动端无限横向滚动：按区间懒加载候选词 */
size_t wowtype_session_candidate_total(const WowtypeSession *s);
int    wowtype_session_candidate_at(const WowtypeSession *s, size_t global_index,
                                    const char **out_text, const char **out_comment);

/* 5. 无拼音联想预测（上屏后调用） */
WowtypeCandidates *wowtype_session_predict(WowtypeSession *s, const char *prev_text, size_t limit);

/* 6. 语音流式 PCM 喂入（移动端绕过 cpal，直接喂 16kHz 16-bit mono PCM） */
int wowtype_voice_feed_pcm(WowtypeVoiceHandle *v, const int16_t *samples, size_t len);
```

---

### 4.5 语音（`voice/`）与同步（`sync/`）移动端适配

- **离线语音**：
  - **Android / 鸿蒙**：键盘服务内直接调用 `AudioRecord` / `AudioCapturer` 采集 16kHz 单声道 PCM，分块调用 `wowtype_voice_feed_pcm`，复用 `wtlocal` 纯 Rust 推理。
  - **iOS**：由于苹果限制 `UIInputViewController` 扩展进程无法申请麦克风权限，采用业界标准接力流程：点击键盘语音键 → 拉起主 App（URL Scheme）→ 主 App 录音并用 `wowtype-voice` 本地识别 → 结果写入 App Group 共享文件并发送 Darwin Notification → 自动切回原应用并在键盘顶部提示上屏。
- **跨设备剪贴板同步（`sync/`）**：
  - 需适配移动端后台限制：Android 10+ 仅前台输入法或获焦应用可读系统剪贴板；iOS 16+ 读取系统剪贴板会触发系统粘贴提示横幅，且键盘扩展需开启“允许完全访问（Full Access）”才能联网与访问共享容器；鸿蒙需申请 `ohos.permission.READ_PASTEBOARD`。
  - 建议移动端默认采取“手动点击发送 / 键盘弹出时单次拉取最新中转条目”策略，避免后台长连接耗电。

---

## 5. 移动三端原生外壳与 FFI 工程方案

### 5.1 Android 端（`mobile/android/`）

- **编译工具链**：使用 `cargo-ndk` 编译目标 `aarch64-linux-android`（主力）、`armv7-linux-androideabi`、`x86_64-linux-android`（模拟器），产出 `libwowtype_android.so` 放入 `app/src/main/jniLibs/`。
- **绑定方式**：推荐在 `bindings/android-jni/` 用薄层 `jni` crate 封装 `wowtype_core`（或引入 Mozilla `UniFFI` 自动生成 Kotlin 绑定，减少手写 JNI 样板代码与内存泄漏风险）。
- **UI 与系统集成**：
  - **软键盘核心区**：继承 `android.inputmethodservice.InputMethodService`。为保证按键触控延迟 <16 ms、避免快速连击掉帧，按键网格建议采用**自定义 `View` + `Canvas` 绘制**（参考 Trime / Fcitx5-Android 实践），而非深层嵌套的 Compose 组件；
  - **候选栏与展开面板**：横向 `RecyclerView` 懒加载调用 `wowtype_session_candidate_at`，配合展开多行网格；
  - **容器设置页**：Jetpack Compose 读取 `spec/config.json` 渲染，统一读写 `wowtype.conf` 与 `custom.tsv`，与桌面端配置完全互通。

### 5.2 iOS 端（`mobile/ios/`）

- **编译工具链**：编译 `aarch64-apple-ios` 与 `aarch64-apple-ios-sim` 静态库（`libwowtype_core.a`），使用 `xcodebuild -create-xcframework` 打包为 `WowtypeCore.xcframework`。
- **绑定方式**：**直接复用 `macos/CWowtype/` 与 `macos/Sources/Shared/` 中的 Swift C-ABI 封装经验**（`module.modulemap` 暴露 `wowtype_core.h`），Swift 零额外转换开销调用 C 函数。
- **UI 与系统集成**：
  - **键盘扩展**：继承 `UIInputViewController`，使用 UIKit 构建低内存占用的轻量软键盘视图（避免在键盘扩展内引入重型 SwiftUI 视图树以节省内存）；
  - **数据共享**：开启 App Groups（如 `group.com.wowtype.shared`），主 App 负责将词库编译为快照存入共享容器，键盘扩展只读 `mmap`；
  - **Jetsam 防护机制**：监听 `didReceiveMemoryWarning()`，收到告警时立即调用核心 API 清空 `Nnlm` 缓存与剪贴板历史；首次启动若检测到上次异常崩溃标记，自动降级为 `IosLite`（关闭 NNLM）。
  - **Full Access 分级**：未开启“允许完全访问”时，纯本地拼音/双拼/五笔/Emoji/计算器/学习 100% 可用；开启后解锁联网互译、跨设备剪贴板同步与主 App 语音接力。

### 5.3 鸿蒙端（HarmonyOS NEXT，`mobile/harmonyos/`）

- **编译工具链**：Rust `1.78+` 已内置 `aarch64-unknown-linux-ohos`（及 `x86_64-unknown-linux-ohos` 模拟器目标），配置 OpenHarmony NDK 中的 `clang` 作为 linker，产出 `libwowtype_ohos.so` 并随 HAP 打包至 `libs/arm64-v8a/`。
- **绑定方式**：在 `bindings/ohos-napi/` 中使用 `napi-ohos` / `ohos-rs` 将核心 C ABI 导出为标准 Node-API（`.so` + `index.d.ts`），供 ArkTS 直接以同步/异步方式调用。
- **UI 与系统集成**：
  - **系统输入法扩展**：实现 `InputMethodExtensionAbility`，通过 `@ohos.inputMethodEngine` 监听 `keyboardDelegate` 的焦点、输入框类型（密码框自动切英文/安全态）与周围文本事件，调用 `textInputClient.insertText` / `deleteForward` 上屏；
  - **面板渲染**：使用 ArkUI 声明式组件绘制 26 键/九宫格面板与横向滚动候选条，借助 `InputMethodPanel` 控制软键盘窗口高度与横竖屏自适应；
  - **数据存储**：通过主 UIAbility 的 `context.filesDir` 与共享沙盒目录存放词库快照与用户词库，结构与 Android/桌面端保持一致。

---

## 6. CI 交叉编译与质量验收体系

在 `.github/workflows/` 中新增移动端质量门禁，确保桌面与移动长期同步演进：

1. **核心交叉编译冒烟（每次 PR 必跑）**：
   - `cargo check --no-default-features --features "mobile-input,sync" --target aarch64-linux-android`
   - `cargo check --no-default-features --features "mobile-input,sync" --target aarch64-apple-ios`
   - `cargo check --no-default-features --features "mobile-input,sync" --target aarch64-unknown-linux-ohos`
2. **内存红线回归测试（每次 PR 必跑）**：
   - 在 Linux CI 中以 `memory_profile = IosLite` 运行 1000 键模拟打字，通过 `/proc/self/status`（`RssAnon` 脏页）断言脏页峰值 **≤ 35 MB**。
3. **移动端算法评测集**：
   - 扩充 `core/tests/`：新增 T9 九宫格常用词/长句 Top1/Top5 评测集、模拟触控高斯偏移的空间纠错评测集，复用现有 `wowtype-eval` 离线框架调参。
4. **配置契约一致性**：
   - 将移动三端配置读写纳入现有 `scripts/test-config-contract.py` 校验，确保 `wowtype.conf` 在六端间可直接拷贝迁移。

---

## 7. 分阶段实施路线图与风险矩阵

### 7.1 里程碑规划

| 阶段 | 周期参考 | 核心交付物 | 验收标准 |
|---|---|---|---|
| **M1：核心解耦与内存瘦身** | 2–4 周 | `mmap_store.rs`、`WTLM v2`、`WTNN v2`、feature 隔离 `curl`/`llama-server`、`WowtypeEngineConfig`、移动端精简词库脚本、三端交叉编译 CI | 桌面三端所有现有测试全绿；`IosLite` 档位脏页 RSS ≤ 35 MB；Android/iOS/OHOS 静态库/动态库编通。 |
| **M2：Android 端 MVP** | 4–6 周 | `bindings/android-jni`、`mobile/android/`（26 键全拼/双拼软键盘 + 候选流 + 设置主 App） | 真机冷启动 <50 ms，逐键延迟 p99 <15 ms；支持导入桌面端 `wowtype.conf` 与 `custom.tsv`。 |
| **M3：移动端核心输入能力** | 4–6 周 | `t9.rs` 九宫格解码、`spatial.rs` 空间纠错、`predict.rs` 联想预测、ABI 1.21 完整落地 | 九宫格常用词 Top1 ≥ 92%，触控偏键纠错准确率优于现有离散邻键纠错；Android 端完整接入。 |
| **M4：iOS 与鸿蒙双端落地** | 各 4–6 周 | `mobile/ios/`（XCFramework + UIKit 键盘 + App Groups + 语音接力）、`mobile/harmonyos/`（OHOS N-API + ArkUI 键盘） | iOS 真机连续高频打字 30 分钟无 Jetsam 强杀；鸿蒙真机通过系统输入法切换与基础打字验收。 |

### 7.2 关键风险与应对策略

| 风险项 | 影响等级 | 应对策略 |
|---|---|---|
| **iOS Jetsam 内存偶发超限** | 高 | 严格分离主 App 建快照与扩展只读 `mmap`；iOS 默认关闭 NNLM 仅保留精简 `WTLM v2`；接入内存告警回调主动释放缓存并保留崩溃降级开关。 |
| **鸿蒙 Rust 工具链 / N-API 版本变动** | 中 | 锁定 OpenHarmony NDK 版本与 `napi-ohos` 依赖版本；核心逻辑全留在 `core` 中，N-API 胶水层保持极薄（仅做参数类型转换），降低升级迁移成本。 |
| **九宫格歧义爆炸导致束搜索延迟上升** | 中 | `t9.rs` 中对每个数字串只保留合法音节，并按高频度剪枝（单位置最多保留 Top-K 音节边）；复用 `Lexicon::has_longer` 前缀指纹表提前剪枝，保证逐键 p99 <15 ms。 |
| **多端软键盘 UI 维护成本高** | 中 | 坚决不在六端强行用跨端 UI 框架画键盘（输入法扩展进程对启动速度和内存极敏感，Flutter/RN 均不适用）；改为共享**声明式键盘布局描述 JSON**（键位、长按符号、主题色），各端原生渲染器统一消费该布局定义。 |
