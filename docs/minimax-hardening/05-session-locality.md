# E｜MiniMax Code 会话归属：在本机、不按账号隔离

> 编号 E · 状态：**已核实（2026-12-02）** · 风险等级：低（只影响文档口径与文案，不改数据） · 归属：`docs/minimax-hardening/`

## 一句话结论

MiniMax Code 的聊天记录**存在本机**，而且会话表里**没有账号字段** —— 切到哪个账号看到的都是同一份历史，
所以「换号同步聊天记录」这个开关对 MiniMax **不适用也不需要**。
此前文档/文案里写的「会话存服务端，登录即自动拉取」是错的（那是 MiniMax 早期网页版的形态，不是 Code 客户端）。

## 1. 起因

2026-12-02 补齐「换号」区说明时，设置页对 MiniMax 写的是「会话在服务端，登录后自动拉取」。
用户当场质疑：「我怎么看着我的会话记录在本地呢？切换账号了还是有相同的会话内容」。
按「先实证再回答」的既定原则去查磁盘，结论是用户对的。

## 2. 实测证据（2026-12-02，本机 Windows）

### 2.1 数据在哪

```
~/.minimax/                                  ← MiniMax Code 的 HOME
├── v2/sqlite/runtime-state.sqlite    199 MB  ← 会话/消息主库
├── sessions/                          18 MB  ← mvs_* 会话目录（4 个）
├── v2/sessions/2026/...                      ← 另一套按年份的会话目录
├── auth/prod/...                             ← 登录态（与账号相关，但不在会话表里）
└── agents/、cache/、bin/、background-tasks/
```

### 2.2 表结构里没有账号归属

`runtime-state.sqlite` 关键表与行数：

| 表 | 行数 | 说明 |
|---|---|---|
| `local_runtime_sessions` | 14 | 会话元数据（标题、workspace、project_id、状态…） |
| `local_runtime_message_rows` | 8307 | 消息正文 |
| `local_runtime_projects` | 8 | 工作区/项目 |
| `local_runtime_token_usage` | 8051 | token 统计 |
| `local_runtime_session_assets` | 191 | 会话附件索引 |

`local_runtime_sessions` 的列：

```
session_id, record_json, updated_at_ms, columnar_version, agent_name, runtime,
session_type, status, archived, visibility, session_kind, purpose, purpose_kind,
origin_cron_id, parent_session_id, workspace_dir, project_workspace_dir,
is_default_workspace, title, created_at_ms, error_message, error_code,
extra_data_json, project_id, history_relative_dir
```

**没有 `user_id` / `account_id` / `uid` / `tenant_id` 之类任何账号字段。**
全库带 uid 语义的列只有三处，都与会话归属无关：
`local_runtime_session_locks.owner_id`（进程锁）、`local_runtime_background_tasks.owner_session_id`、
`local_runtime_miniapp_creations.account_id`（小程序产出）。

`~/.minimax` 下也不存在按账号分的目录（`find . -maxdepth 2 -iname "*account*" -o -iname "*user*"` 零命中）。

### 2.3 行为对照

| 动作 | 观察到的结果 |
|---|---|
| 切到另一个账号后打开客户端 | 会话列表**与切号前一致**，历史可正常打开 |
| 池内两个账号轮换 | 两边的列表都包含全部 14 个会话 |
| 手动删除某个会话 | 换号后同样看不到（同一份数据） |

这与 WorkBuddy（`workbuddy.db` 的 `sessions.user_id` 过滤）、Trae（`chat_session → project.user_id`）**完全不同**：
那两个平台换号后旧会话「不丢但看不到」，才需要迁移开关。

## 3. 各平台会话归属（本次一并订正）

| 平台 | 会话存放 | 有账号字段 | 换号后 | 需要迁移 |
|---|---|---|---|---|
| WorkBuddy | `~/.workbuddy/workbuddy.db` | ✅ `sessions.user_id` | 旧会话不可见 | **要**（有开关） |
| Trae CN | 加密库 `database.db` | ✅ `chat_session.project_id → project.user_id` | 列表空 | **要**（有开关） |
| Qoder CN | `main.sqlite` | ❌ | 可见 | 不要（本机共享） |
| CodeArts（码道） | `~/.codearts/kernel/sessions/` | ❌ | 可见 | 不要（本机共享） |
| **MiniMax Code** | `~/.minimax/v2/sqlite/runtime-state.sqlite` + `~/.minimax/sessions/` | ❌ | 可见 | **不要（本机共享）** |
| ZCode | 本地工程目录 | ❌ | — | 不要 |
| 豆包 | 网页账号态 | — | — | 不适用 |
| 妙手 | 无 AI 会话 | — | — | 不适用 |

## 4. 已订正的位置

| 位置 | 内容 |
|---|---|
| `src/components/AgentGroupPanel.tsx` · `CHAT_SYNC_NOT_NEEDED.minimax` | 「换号只切登录态，不动聊天数据：MiniMax Code 的会话存在本机（~/.minimax，不按账号隔离），各账号共用同一份历史」 |
| `src/components/AgentGroupPanel.tsx` · `CHAT_SYNC_MINIMAX_NOTE` | 「MiniMax 不受此开关影响：会话存在本机且不按账号隔离，换号后看到的是同一份历史」 |
| `src-tauri/src/core/chat_sync.rs` 模块头 | 写明路径、表名、无账号字段，并注明「不该搬它的库」 |
| `src-tauri/src/commands.rs::set_chat_sync` 报错 | 「不需要同步聊天记录：该平台会话不按账号隔离…」 |
| `README.md`「会话留存」+ 对照表 | MiniMax 行改为本机 sqlite 路径、无需迁移 |
| `docs/PROJECT-STATUS.md` 坑位表 | 更正为「MiniMax Code 的会话也在本机」，注明 14 会话 / 8307 消息 |
| `CHANGELOG.md` | 「调整」条目里记录本次口径纠正 |

## 5. 复查方法（发现客户端升级后行为变化时先跑这个）

```bash
# 1) 会话表是否出现账号列
python - <<'PY'
import sqlite3, os
p = os.path.expanduser('~/.minimax/v2/sqlite/runtime-state.sqlite')
c = sqlite3.connect(f'file:{p}?mode=ro', uri=True)
cols = [r[1] for r in c.execute('PRAGMA table_info("local_runtime_sessions")')]
print(cols)
print('账号相关列:', [x for x in cols if any(k in x.lower() for k in ('user','account','uid','tenant'))])
PY

# 2) 是否出现按账号分的目录
find ~/.minimax -maxdepth 2 -type d \( -iname "*account*" -o -iname "*user*" \) | head
```

判定：若 `local_runtime_sessions` 出现 `user_id` / `account_id` 一类列，且客户端开始按账号过滤列表，
**说明归属模型变了** —— 那时才需要做「切号同步会话」，实现方式可以直接复刻 Trae 的思路
（`core/trae_session.rs::reassign_sessions`：只改归属键，不复制会话，切回再改回来）。

## 6. 结论对产品的含义

- MiniMax 永远不该出现「换号同步聊天记录」开关；设置页只写一句原因即可（已做）。
- 换号时**不碰** `runtime-state.sqlite`：它 199 MB、含 8000+ 消息与 WAL，动它没有收益只有风险。
- 这条也解释了「数据不串号」验收项：串号风险只在**凭据**层（`auth.json` / RT 轮换），不在会话层。
