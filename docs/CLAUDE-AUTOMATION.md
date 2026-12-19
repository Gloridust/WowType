# Claude 自动化：issue 和 PR 的流水线

GitHub Actions 里跑 Claude（[anthropics/claude-code-action](https://github.com/anthropics/claude-code-action)），
把「新 issue → 修 → CI → 评审」串起来。Claude 读仓库根目录的 [CLAUDE.md](../CLAUDE.md)（代码地图、验证命令、改排序的规矩、
回复的口吻、标签）。

```
新 issue ──► claude-triage：打标签、找重复、缺信息时追问、文档里有答案的直接答（一条评论）
                │
                ▼ 维护者看过，给 issue 打 claude-fix（或者评论「@claude 修一下」）
           claude：开 claude-bot/ 分支改 → 跑测试 → 开 PR 到 pre-release
                │
                ▼ CI 跑一轮（二十分钟左右）
           claude-ci-fix：claude-bot/ 分支的 CI 挂了就读日志修，最多两次，再不行交给维护者
                │
                ▼ 维护者看 PR；要改就在 PR 里「@claude 改一下 xxx」
           维护者合进 pre-release → 攒一批合进 main → 发版

社区 PR ──► claude-review：评审一次，行内评论 + 一条总评，只评论
每周一  ──► claude-digest：刷新「🗂 维护看板」issue 的正文
```

**人守三道关**：修什么（打 `claude-fix`）、合并 PR、发版。Claude 不合并、不打 tag、不发 release。
打 `claude-fix` 之前先把 issue 读一遍：issue 的正文会原样交给能改代码、跑测试的 Claude（见下面「安全」）。

## 一次性配置

1. 装 Claude GitHub App：<https://github.com/apps/claude>，授权给这个仓库。
2. 配凭据：仓库 Secret `CLAUDE_CODE_OAUTH_TOKEN`（和 WechatOnCloud 共用同一个就行）。在自己的终端里：
   ```bash
   gh secret set CLAUDE_CODE_OAUTH_TOKEN --repo Gloridust/WowType
   ```
   它会提示粘贴；手边没有就重新跑一次 `claude setup-token` 生成。token 不要贴进任何对话、issue 或文件。
3. 建标签：`.github/claude/setup-labels.sh`（只建新标签，GitHub 自带的那几个不动）。
4. **`main` 和 `pre-release` 上都要有这些文件，而且两边一模一样。** GitHub 按事件从不同的分支读 workflow 文件：
   - 新 issue、issue 和 PR 下的普通评论、打标签、定时任务、`workflow_run`（分诊、`claude.yml` 的大部分触发、看板、
     评审、CI 自动修）只读默认分支 `main` 上的；
   - PR 自己的事件（`claude-review-trigger.yml` 的信号，`claude.yml` 里 PR 行内评论、PR 评审里的 @claude）读的是
     PR 合进目标分支以后的样子，也就是目标分支上的文件。PR 大多开到 `pre-release`，fork 来的也有开到 `main` 的；
   - `claude.yml`、`claude-ci-fix.yml` 换 Claude App 令牌时还要求这次跑的文件和 `main` 上的一模一样，不一样就直接
     跳过（运行是绿的，但什么也没干）。

   只合进 `pre-release`、`main` 上还没有时，issue 触发的、定时的都不跑，PR 上的信号照跑但没有评审，不报错、不挂红叉。
   要么等下一次 pre-release 合进 main 一起生效；要么把同一个提交也带进 `main`（比如 cherry-pick 到 main，或者
   再开一个到 main 的 PR），两边就齐了。以后改这几个文件也一样：两边一起改，别让它们不一样。
5. 看板 issue 第一次建出来以后，在 issue 页面点「Pin issue」置顶。
6. **强烈建议**：给 `main`、`pre-release`、`release` 和 `v*` 标签加规则集，只让自己（仓库管理员）改，
   见下面「安全」最后一条。不加的话，Claude App 的令牌能推这些分支、打 `v*` 标签（打了就会发版）。

## 各个 workflow

| 文件 | 什么时候跑 | 能做什么 | 令牌 | 模型 |
|---|---|---|---|---|
| `claude-triage.yml` | 新 issue（维护者、机器人开的除外）；手动补跑 | 只读代码和 issue，结论交给下一步打标签、发一条评论 | 只读（Claude）/ issues: write（发评论那一步） | Sonnet |
| `claude.yml` | 有写权限的人 @claude；给 issue 打 `claude-fix` | 改代码、开 `claude-bot/` 分支和 PR（到 pre-release）、在 PR 上接着改、按要求评审 | Claude App（`GITHUB_TOKEN` 只读） | Opus |
| `claude-review-trigger.yml` | 社区 PR 打开、重开、转成可评审 | 什么也不做，只是给下一个发信号 | 无 | — |
| `claude-review.yml` | 上一个跑完；手动跑 | 只读 diff，结论交给下一步发成一条 COMMENT 评审 | 只读（Claude）/ pull-requests: write（发评审那一步） | Opus |
| `claude-ci-fix.yml` | `CI` 在 Claude 开的 `claude-bot/` PR 上挂了 | 读日志、修、推回同一个分支，每个 PR 最多两次 | 留计次评论那步 issues、pull-requests 写 / 修的那步 Claude App（`GITHUB_TOKEN` 只读） | Opus |
| `claude-digest.yml` | 每周一 9:00（北京时间）；手动 | 只读，结论交给下一步覆盖看板 issue 的正文 | 只读（Claude）/ issues: write（改看板那一步） | Sonnet |

手动跑：

```bash
gh workflow run claude-triage.yml -f issue=123    # 补跑分诊
gh workflow run claude-review.yml -f pr=123       # 评审任意 PR（自己的、评过的也评）
gh workflow run claude-digest.yml                 # 现在就刷新看板
```

改了 workflow 想在合并前试（改完记得 `main`、`pre-release` 两边都要带上，见上面「一次性配置」第 4 条）：文件已经在 `main` 上的，`gh workflow run <文件> --ref <分支>` 跑分支上的版本
（只对 triage、review、digest 有用；`claude.yml`、`claude-ci-fix.yml` 只能在 `main` 上跑）。
每次运行最后一步「Report denied tool calls」把被拒绝的工具调用打成 warning，照着调 `--allowedTools`。

## 安全

issue、PR、评论、diff、CI 日志都可能是外人写的，可能藏着提示注入。下面分开说各个 workflow 挡住了什么、没挡住什么。

**读外人内容的三个（分诊、评审、看板）：Claude 手里没有能写的东西。**

- 分成两个任务。跑 Claude 的那个，`GITHUB_TOKEN` 只有读权限，没有 `id-token: write`（换不到 Claude App 的令牌）；
  工具只有读文件和几条只读的 `gh` 子命令，权限模式是 `default`（没列的一律拒绝），评审连 `git` 都不让跑
  （`git log --output=…` 能写文件），改到的文件的提交历史由前一步先算好；文件只能读工作区里的
  （`blockReadsOutsideWorkingDirectories`，另外 `/proc`、`/tmp`、家目录里的配置单独拒绝），读不到环境变量里的令牌。
  结论按固定格式（`--json-schema`）交出来。
- 另一个任务不跑 Claude：按白名单打标签（`claude-fix`、`wontfix` 这类不在里面）、发一条评论或评审、改看板。
  发之前查一遍有没有像密钥的字符串（`sk-ant-`、`ghs_`、JWT、很长的 base64），有就不发、任务报错；
  分诊评论和看板里的 `@` 后面插一个零宽空格，不去通知别人。
- 就算被注入，最多影响那一个 issue 的标签和那一条评论、评审、看板的内容。

**能改代码的两个（`claude.yml`、`claude-ci-fix.yml`）：只认自己人，但别把命令白名单当成沙箱。**

- `claude.yml` 只有对仓库有写权限的人能触发（先按 author_association 筛，action 自己再查），fork 来的 PR 上不跑；
  `claude-ci-fix.yml` 只管本仓库 `claude-bot/` 开头、PR 由 Claude App 开的分支，分支名只认字母数字和 `._/-`。
- 权限模式是 `acceptEdits`，命令只能用列出来的构建、测试、只读的 `git` 和 `gh`；`claude.yml` 推送走 action 自带的脚本，
  只能推自己的分支；ci-fix 只允许一条 `git push origin HEAD:<这个 PR 的分支>`。
- workflow 自带的 `GITHUB_TOKEN` 在这两个里只读；推送、评论用 Claude App 的令牌（不传 `github_token`：用
  `GITHUB_TOKEN` 推的提交不会触发 CI）。App 的令牌只要了 contents、pull-requests、issues 写和 actions 读，
  没有 workflows 权限，推不了改 `.github/workflows/` 的提交。
- **但是**：Claude 能改文件、能跑 `cargo test`、`scripts/*.sh` 这些会执行仓库代码的命令，等于能跑它自己写的任何代码；
  那段代码看得到 App 的令牌（对整个仓库有 contents 写权限）。所以如果 issue 正文里的提示注入骗过了 Claude，
  最坏能推任何分支、打任何标签——包括 `main`、`release`（NixOS 用户跟的分支）和 `v*`（会触发发版）。
  白名单管的是 Claude 敲什么命令，管不了测试里跑的代码。挡这一条靠两样：
  - 打 `claude-fix`、@claude 之前读过 issue 和评论，看着可疑的不交给 Claude；
  - 给要紧的分支和标签加规则集，只让仓库管理员改（下面的命令）。App 的令牌就推不动它们了，最坏只能动 `claude-bot/`
    这类普通分支、开 PR、发评论，这些都要人合并才进得去。

**社区 PR 的代码不执行。** 评审检出的是 PR 的目标分支，PR 的改动只用 `gh pr diff` 读。
没用 `pull_request_target`：GitHub 从 2026-12-02 起默认拦下公开仓库的 `pull_request_target`（要到
Settings → Actions → Policies 另外放行），fork 的 PR 走 `pull_request` 又拿不到 secret。所以用一个什么都不做的
`pull_request` 信号（`claude-review-trigger.yml`）加 `workflow_run`：`workflow_run` 跑的是 `main` 上的文件，fork 改不了；
信号那个文件 fork 能改，所以评审那边按 GitHub 的数据重新核对作者、是不是草稿，每个 PR 只自动评一次。
第一次提 PR 的人，信号和 CI 一样要维护者点「Approve and run workflows」才跑，也就不会自动花评审的额度。

**其它**

- `claude-bot/` 是 Claude App 用的分支前缀；`claude/` 留给维护者本地 Claude Code 的分支，ci-fix 不会碰。
- Telegram 群通知（`telegram-notify.yml`）跳过机器人的评论，Claude 的进度评论不会推到群里。
- `@claude` 前后要有空格或标点（`请@claude` 这样连着写不触发）。

**规则集（建议加）。** 在 Settings → Rules → Rulesets 里加，或者在自己的终端跑下面三条。
`actor_id: 5` 是仓库管理员角色，`15368` 是 GitHub Actions（发版时 CI 要移动 `release` 分支）。

```bash
# main、pre-release：只有管理员能推、能删，不许强推
gh api repos/Gloridust/WowType/rulesets -X POST --input - <<'JSON'
{"name": "main 和 pre-release 只让管理员改", "target": "branch", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/heads/main", "refs/heads/pre-release"], "exclude": []}},
 "rules": [{"type": "update"}, {"type": "deletion"}, {"type": "non_fast_forward"}],
 "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}]}
JSON

# release：发版时 CI（GitHub Actions）要强推，也放行
gh api repos/Gloridust/WowType/rulesets -X POST --input - <<'JSON'
{"name": "release 只让管理员和发版 CI 改", "target": "branch", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/heads/release"], "exclude": []}},
 "rules": [{"type": "update"}, {"type": "deletion"}, {"type": "non_fast_forward"}],
 "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"},
                   {"actor_id": 15368, "actor_type": "Integration", "bypass_mode": "always"}]}
JSON

# v* 标签：只有管理员能打、能改、能删
gh api repos/Gloridust/WowType/rulesets -X POST --input - <<'JSON'
{"name": "v* 标签只让管理员打", "target": "tag", "enforcement": "active",
 "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}},
 "rules": [{"type": "creation"}, {"type": "update"}, {"type": "deletion"}],
 "bypass_actors": [{"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}]}
JSON
```

加了以后自己照常 `git push`、合 PR、打标签（管理员直接放行）；Nix 词库那个自动 PR 照样开，合并还是自己点。

## 花多少

- 分诊、看板用 Sonnet，改代码、评审、修 CI 用 Opus。每个都有 `--max-turns` 和 `timeout-minutes`。
- 评审每个社区 PR 只自动跑一次，推新提交不会重跑；要再评就手动跑。维护者自己的 PR 不自动评，要评在 PR 里「@claude review」。
- 维护者自己开的 issue、机器人开的 issue 不分诊。CI 自动修每个 PR 最多两次（数 ci-fix 自己在 PR 里留的标记评论）。
- 用的是 Claude 订阅的额度（OAuth token）。想改用 API 计费：存一个 `ANTHROPIC_API_KEY` Secret，把各 workflow 里的
  `claude_code_oauth_token` 换成 `anthropic_api_key: ${{ secrets.ANTHROPIC_API_KEY }}`。

## 调整

- 标签：改 `.github/claude/setup-labels.sh`，同时改 `claude-triage.yml` 里的 `--json-schema` 和 apply 那一步的白名单，
  再改 CLAUDE.md「issue 标签」。
- 允许的命令：改各 workflow `claude_args` 里的 `--allowedTools`。嫌 `claude.yml` 太拘束，可以把 `--permission-mode acceptEdits`
  换成 `auto`（没列的命令交给 Claude Code 的安全审查决定，不再一律拒绝）。
- 换模型：改 `--model`。
