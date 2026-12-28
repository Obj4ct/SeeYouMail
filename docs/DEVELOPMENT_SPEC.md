# SeeYouMail（思邮）开发与技术架构设计文档

- **项目名称**：SeeYouMail（中文名：思邮）
- **仓库路径**：`E:\SeeYouMail`
- **开源协议**：Apache-2.0（正式立项后根目录配套 `LICENSE` 与 `NOTICE`）
- **目标平台**：V1 专注 **Windows 10 / 11 (x86_64)**，架构层抽象平台接口以预留 macOS / Linux 扩展
- **商业与成本约束**：**0 自建服务器**、**0 付费 AI API**、纯本地优先（Local-First）

---

## 1. 产品定位与硬性性能指标（SLA）

思邮的核心竞争力是**在不牺牲现代 UI 颜值和完整 HTML 邮件体验的前提下，将后台常驻占用压榨到极致**。以下指标作为各里程碑验收红线：

| 指标项 | V1 验收红线 | 理想目标值 | 备注 |
| :--- | :--- | :--- | :--- |
| 后台常驻内存（Private Working Set） | **≤ 5 MB** | **2 – 4 MB** | 前台进程退出后，仅 `seeyoumail-daemon.exe` 挂载多账号 IMAP `IDLE` 待机 |
| 后台待机 CPU 占用 | **< 0.1%** | **~0%** | 事件驱动（`IDLE` 长连接 + 低频兜底定时器） |
| 前台关闭后内存回落 | **30s 后归零** | 可配置 `0s / 30s / 120s` | `seeyoumail-ui.exe` 彻底 `exit(0)`，由 OS 100% 回收 WebView2 内存 |
| 前台唤起耗时（热态 / 冷态） | 热态 < 50ms / 冷态 ≤ 0.8s | 热态瞬开 / 冷态 ~0.4s | 30s 宽限期内热态零延迟；冷态直读 SQLite WAL 首屏秒出 |
| 本地全文搜索耗时 | ≤ 100ms（5 万封） | ≤ 30ms | SQLite FTS5 本地检索 |
| 安装包体积（NSIS / 便携 ZIP） | ≤ 15 MB | **6 – 12 MB** | 复用系统自带 Edge WebView2 运行时，不打包 Chromium |

---

## 2. 总体架构：冷热双进程分离

传统单进程 Tauri/Electron 客户端即使销毁或隐藏窗口，主进程仍会因加载 `WebView2Loader`、前端嵌入资源、COM 图形对象、大尺寸 SQLite 缓存与堆碎片而滞留在 30–150 MB。思邮从进程边界一刀切，拆分为**微守护进程**与**即用即毁前台进程**：

```mermaid
flowchart LR
    subgraph OS["Windows 用户空间"]
        subgraph Daemon["1. 后台常驻进程 seeyoumail-daemon.exe (2-5 MB)"]
            Tray["Win32 原生托盘 & Toast"]
            Sync["单线程异步引擎<br/>IMAP IDLE / SMTP / OAuth2 / 代理"]
            OTP["本地正则验证码提取"]
            IPC_S["Named Pipe RPC 服务端"]
            DB_W["SQLite 单写连接<br/>cache_size=-512KB"]
        end

        subgraph UI["2. 按需前台进程 seeyoumail-ui.exe (关窗30s后=0 MB)"]
            Tauri["Tauri 2 (WebView2 + Mica)"]
            React["React + Tailwind + shadcn/ui"]
            DB_R["SQLite 并发只读连接 (WAL)<br/>列表 / 正文 / FTS5 秒搜"]
            IPC_C["Named Pipe RPC 客户端"]
        end

        Storage[("本地存储<br/>SQLite WAL + Blobs<br/>Credential Manager / DPAPI")]
    end

    MailSrv[("外部邮件服务器<br/>QQ / 163 / 企业邮 / Gmail / Outlook")]

    Sync <-->|"TLS (Schannel) / 可选账号独立代理"| MailSrv
    DB_W -->|"串行写入"| Storage
    Storage -->|"WAL 并发只读"| DB_R
    IPC_C <-->|"命令 / 实时推送事件"| IPC_S
    Tray -.->|"点击托盘或通知拉起"| Tauri
```

### 2.1 核心架构铁律

1. **单写多读（Single-Writer, Multi-Reader）**：
   - 仅 `seeyoumail-daemon` 执行 SQLite 写入（新邮件入库、已读/星标/文件夹变更、发信队列状态更新、草稿提交）。
   - `seeyoumail-ui` 以只读模式打开同一个 SQLite WAL 数据库，负责极速首屏渲染、邮件正文读取与 FTS5 全文搜索；所有写意图通过 Named Pipe 发给 `daemon` 执行，从根源消除数据库锁冲突与双进程状态脑裂。
2. **后台零 UI 依赖**：
   - `seeyoumail-daemon` **严禁依赖** `tauri`、`wry`、`tao`、`webview2` 及任何前端静态资源。
3. **跨平台解耦边界**：
   - 平台相关能力全部封装在 `crates/platform` 的 Trait 中（`TrayHost`、`Notifier`、`CredentialStore`、`IpcTransport`、`MemoryTrimmer`、`SystemProxyReader`），V1 提供 `windows` 实现，未来扩展 macOS / Linux 无需改动 `core` 与 `ui`。

### 2.2 代码仓库目录规划（Cargo + pnpm Monorepo）

```text
E:\SeeYouMail\
├── LICENSE                         # Apache-2.0 协议全文
├── NOTICE                          # 版权与归属声明
├── README.md
├── Cargo.toml                      # Rust Workspace 根配置
├── package.json                    # 前端脚本与工作区入口 (pnpm)
├── docs/
│   └── DEVELOPMENT_SPEC.md         # 本开发架构文档
├── crates/
│   ├── core/                       # 平台无关核心库：DB Schema、IMAP/SMTP、MIME、OAuth2、代理、OTP、线程聚合
│   ├── proto/                      # Daemon <-> UI 共享 IPC 请求/响应/事件协议定义
│   ├── platform/                   # OS 抽象层（Win32 托盘、Toast、Schannel/代理、CredMan/DPAPI、EmptyWorkingSet）
│   └── daemon/                     # 独立轻量二进制 seeyoumail-daemon.exe（目标常驻 2-5 MB）
├── apps/
│   └── desktop-ui/                 # Tauri 2 前台应用 seeyoumail-ui.exe（关窗后自动退出）
│       ├── src-tauri/              # Tauri 壳：Mica 效果、只读 SQLite 桥接、IPC 桥接、30s 延迟销毁状态机
│       └── src/                    # React + TypeScript + Tailwind + shadcn/ui 前端源码
├── assets/                         # 图标、托盘矢量/ICO、默认规则（otp-rules.json、providers.json）
└── packaging/
    ├── nsis/                       # Windows 安装包脚本（含开机自启选项与 WebView2 引导）
    └── portable/                   # 绿色便携版打包脚本（自动写入 portable.flag）
```

---

## 3. 核心攻坚：如何把后台稳稳压在 2–5 MB

### 3.1 `seeyoumail-daemon.exe` 内存压榨 7 条硬规

| 序号 | 优化手段 | 具体实现 | 收益 |
| :--- | :--- | :--- | :--- |
| 1 | **原生系统 TLS** | Windows 下使用系统自带 **Schannel**（Rust `schannel` / `native-tls`），**禁止静态链接 OpenSSL** | 省去 3–6 MB 二进制映射与加密缓存 |
| 2 | **单线程异步运行时** | 使用 `tokio::runtime::Builder::new_current_thread()`，所有账号的 IMAP `IDLE`、定时器、Pipe 监听共享 **1 个事件线程**（仅在阻塞型 MIME 解析/磁盘 I/O 时按需借用最多 1 个短生命周期阻塞线程） | 避免多线程栈空间与 allocator 线程本地缓存（tcache）成倍膨胀 |
| 3 | **Win32 原生托盘与通知** | 直接调用 `windows-sys` 的 `Shell_NotifyIconW`（隐藏消息窗口）与 WinRT Toast XML，不引入任何跨平台厚重 GUI 封装 | 托盘与通知内存占用 < 200 KB |
| 4 | **SQLite 严格内存限额** | Daemon 连接初始化强制执行：<br>`PRAGMA journal_mode = WAL;`<br>`PRAGMA cache_size = -512;`（限 512 KB）<br>`PRAGMA mmap_size = 0;`（禁用大内存映射）<br>`PRAGMA temp_store = FILE;`<br>每轮同步结束后立即执行 `PRAGMA shrink_memory;` | 把 SQLite 常驻开销锁死在 1 MB 以内 |
| 5 | **流式解析、零大对象驻留** | IMAP 拉取邮件与附件时边读流边落盘，正文字段和附件内容写完即 `drop`，后台内存绝不缓存邮件列表、HTML 正文或位图 | 即使收到 50 MB 附件，峰值内存也只多占几百 KB 缓冲区 |
| 6 | **空闲工作集裁剪** | 每轮收信或 UI 断开 10 秒无活动后，调用 `EmptyWorkingSet(GetCurrentProcess())`（`K32EmptyWorkingSet`）释放非活跃冷页 | 任务管理器中 Private Working Set 可压至 **1.5 – 4 MB** |
| 7 | **极限 Release 编译** | `[profile.release]` 启用 `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`, `strip = true` | 显著缩小二进制与只读代码段映射 |

### 3.2 前台窗口“延迟 30 秒自动销毁”状态机

为了兼顾**“刚关掉突然想复查验证码时 0 秒瞬开”**与**“放后台彻底归零内存”**，前台进程遵循严格的状态机：

```mermaid
stateDiagram-v2
    [*] --> ColdExited: 仅 Daemon 运行 (2-5 MB)
    ColdExited --> ActiveVisible: 点击托盘 / 点击新邮件通知 / 双击快捷方式
    ActiveVisible --> HiddenGrace: 用户点击关闭(X)缩到托盘
    HiddenGrace --> ActiveVisible: 宽限期内(默认30s)再次唤起 → 取消销毁，0秒瞬开
    HiddenGrace --> Flushing: 宽限期满(可配置 0s/30s/120s)
    Flushing --> ActiveVisible: 恰好唤起 → 中断退出
    Flushing --> ColdExited: 草稿自动落盘 + 通知 Daemon + exit(0) 释放 100% UI 内存
```

- **草稿零丢失保护**：进入 `HiddenGrace` 时立刻静默触发一次草稿防抖落盘；若用户正在编辑且有未提交内容，进入 `Flushing` 前通过前端 `beforeUnloadFlush` 同步写入 SQLite `drafts` 与恢复现场（当前打开的邮件 ID、滚动位置、写信窗口状态），下次打开无缝还原。
- **独立设置项**：设置页提供下拉选项：`立即释放 (0 秒)` / `推荐平衡 (30 秒)` / `高频使用 (2 分钟)` / `仅最小化不销毁（不推荐）`。

---

## 4. 邮件协议、OAuth2 认证与网络代理

### 4.1 协议栈选型（Rust 生态）

| 能力 | 推荐方案 | 说明 |
| :--- | :--- | :--- |
| IMAP 客户端 | `async-imap` + 自定义兼容适配层 | 支持 TLS/STARTTLS、`IDLE`、`UID FETCH`、`CONDSTORE`、`IMAP ID` |
| SMTP 发信 | `lettre`（仅启用 `tokio1-native-tls` + `builder` + `smtp-transport`，关闭冗余特性） | 支持 TLS/STARTTLS、`AUTH LOGIN/PLAIN/XOAUTH2` |
| MIME 解析 | `mail-parser` | 纯 Rust 零拷贝高性能解析，覆盖 GBK/GB18030/Shift-JIS/Big5/UTF-8 各种中文与老式邮局乱码 |
| 代理连接 | `tokio-socks` + 自写轻量 HTTP CONNECT 隧道 | 挂在 TCP 建连与 TLS 握手之间，天然支持 IMAP/SMTP/OAuth 复用 |
| OAuth2 流程 | 轻量自实现 PKCE + `tiny_http` / 单次 Tokio TCP 监听 `127.0.0.1:0` | 极小体积，避免引入重型 Web 框架 |

### 4.2 主流邮箱内置预设与常见坑点适配

内置 `assets/providers.json`，用户输入邮箱后缀自动识别主机与端口：

| 邮箱类型 | IMAP 主机/端口 | SMTP 主机/端口 | 默认认证方式 | 关键适配坑点 |
| :--- | :--- | :--- | :--- | :--- |
| **QQ 邮箱** | `imap.qq.com:993` (SSL) | `smtp.qq.com:465` (SSL) | 授权码 | 需引导用户在网页端开启 IMAP 并生成 16 位授权码 |
| **网易 163 / 126** | `imap.163.com:993` (SSL) | `smtp.163.com:465` (SSL) | 授权码 | **核心坑点**：登录后必须发送 **RFC 2971 `IMAP ID` 命令**声明客户端信息，否则网易会拒绝 `SELECT` 并返回 `Unsafe Login` |
| **阿里 / 腾讯企业邮** | `imap.qiye.aliyun.com:993` / `imap.exmail.qq.com:993` | `465` (SSL) | 密码/授权码 | 支持自定义域名自动探测 MX 或手动填入 |
| **Gmail** | `imap.gmail.com:993` (SSL) | `smtp.gmail.com:465` (SSL) | **OAuth 2.0** 或应用专用密码 | 需走代理（国内）；已发送邮件由 Gmail 自动写入 `[Gmail]/Sent Mail`，发信后**不可重复 APPEND** |
| **Outlook / M365** | `outlook.office365.com:993` (SSL) | `smtp.office365.com:587` (STARTTLS) | **OAuth 2.0** | 严格要求 `XOAUTH2` 令牌，需按微软 scope (`IMAP.AccessAsUser.All`, `SMTP.Send`, `offline_access`) 申请 |
| **通用自定义** | 用户手动填写 | 用户手动填写 | 密码 / 授权码 | 支持 SSL/TLS、STARTTLS、自签证书显式信任确认 |

### 4.3 Gmail / Outlook OAuth 2.0 桌面端实现方案（0 服务器）

1. **授权流程（RFC 8252 Native App 规范）**：
   - 本地生成 `code_verifier` 与 `code_challenge`（PKCE `S256`）及随机 `state`。
   - Daemon 临时绑定本地随机端口 `http://127.0.0.1:<port>/oauth/callback`（仅监听环回地址，5 分钟超时自动关闭）。
   - 拉起系统默认浏览器访问 Google / Microsoft 授权页（**不内嵌 WebView 登录**，更安全且符合 Google 安全规范）。
   - 回调收到 `code` 后，通过**该账号配置的代理**（如 Gmail 账号的本地代理）向令牌端点换取 `access_token` 与 `refresh_token`。
   - 凭据加密存入系统凭据库；IMAP/SMTP 登录使用 `AUTH=XOAUTH2`。
2. **令牌静默刷新**：
   - 每次建连或到期前 5 分钟自动通过 `refresh_token` 续期，对用户无感。
3. **关于 Google OAuth 公开上架审核的务实策略**：
   - 架构原生支持**内置默认 Client ID**，同时在“高级选项”开放**用户自定义 Client ID** 与**应用专用密码（App Password）一键切换**，避免个人/测试阶段被 Google CASA 付费安全审计卡住脖子。

### 4.4 渐进式本地优先同步引擎

1. **首次建账快速出屏**：
   - 优先拉取文件夹列表（识别特殊用途属性 `\Inbox`, `\Sent`, `\Drafts`, `\Trash`, `\Junk`, `\Flagged`）。
   - 对收件箱先拉取最近 **90 天**（设置可选 `30 天 / 90 天 / 1 年 / 全部`）的信封头（`ENVELOPE` + `FLAGS` + `INTERNALDATE` + `BODYSTRUCTURE`）与正文文本，最快速度让用户看到最新邮件。
   - 90 天之前的历史邮件在低优先级后台分批（每批 100 封）仅同步**元数据与邮件头**（供本地秒搜），不拉正文；用户点开某封老邮件时按需实时拉取并永久缓存在本地。
   - **所有附件一律默认按需下载**（仅记录文件名、大小、MIME 类型、part_id，点击下载或预览时流式拉取到缓存目录）。
2. **实时推送与断线自愈**：
   - 活跃账号的 `INBOX` 保持 `IMAP IDLE` 长连接；每 **22 分钟**主动发送 `DONE` 并重新 `IDLE`（规避 RFC 29 分钟上限及家用路由器 NAT 静默断流）。
   - 监听 Windows 网络状态变化与休眠唤醒事件（`WM_POWERBROADCAST`），电脑休眠醒来瞬间重建 `IDLE` 并触发一次增量补齐。
   - 非 `INBOX` 文件夹采用低频后台增量同步（默认 10 分钟，或用户切到该文件夹时立即同步）。

### 4.5 按账号独立代理设计

- 每个账号独立保存代理模式：`Direct`（直连，默认）/ `System`（自动读取 Windows 系统代理 `Internet Settings`）/ `Custom`（自定义 `socks5://` 或 `http://` 及可选用户名密码）。
- 同一账号的 **IMAP、SMTP、OAuth2 令牌交换**全部走该账号的代理策略；典型场景下可实现 **Gmail 走本地代理、QQ/163/企业邮直连**，互不干扰。

### 4.6 可靠发信队列（5 秒撤回 + 断网重试）

发信流程不阻塞前端界面，全部交由 Daemon 持久化到 `outbox_queue` 表：

1. 用户点击“发送” → 前台将草稿组装为标准 RFC 5322 数据流并提交给 Daemon，状态设为 `PENDING_UNDO`，同时启动 **5 秒撤回倒计时**（设置中可调 `0 / 5 / 10 秒`），界面底部弹出可点击的“撤销发送”轻提示条。
2. 5 秒内点击撤销 → 状态改为 `CANCELLED`，原封不动退回草稿编辑态，从未触碰网络。
3. 倒计时结束 → Daemon 进入 `SENDING`，附带全局唯一 `Message-ID` 作为幂等键防止重复发送。
4. 若断网或遇到 4xx 临时错误 → 状态转 `RETRY_WAIT`，按 `10s → 30s → 2m → 5m → 15m` 指数退避重试（网络恢复立即触发）；遇到 5xx 永久错误（如收件人不存在）→ 标为 `FAILED` 并弹系统通知提醒用户。
5. 发信成功后，若非 Gmail 等自动归档服务商，按需执行 `IMAP APPEND` 写入远端“已发送”文件夹。

---

## 5. 本地存储、数据库 Schema 与中文全文检索

### 5.1 双形态存储路径策略

启动时检测程序可执行文件同级目录是否存在 `portable.flag`：

- **标准安装版（默认）**：`%LOCALAPPDATA%\SeeYouMail\`
- **绿色便携版（检测到 `portable.flag`）**：`<ExeDir>\data\`

目录结构：
```text
<DataDir>/
├── mail.db              # SQLite 主库（WAL 模式）
├── mail.db-wal / -shm   # WAL 临时文件
├── blobs/               # 大正文(>64KB)、原始 .eml 缓存、已下载附件（按 sha256 前两位分桶）
├── config.json          # 非敏感基础配置（语言、主题、窗口销毁秒数、代理开关）
├── secrets.dpapi        # 仅便携模式存在：DPAPI 加密凭据包（标准模式存 Windows Credential Manager）
└── logs/                # 滚动日志（保留最近 3 个文件，单文件上限 2 MB）
```

### 5.2 核心 SQLite 表结构（精简关键字段）

```sql
-- 1. 邮箱账号表（不含明文密码/Token，仅存凭据引用键 secret_ref）
CREATE TABLE accounts (
    id              TEXT PRIMARY KEY,
    email           TEXT NOT NULL UNIQUE,
    display_name    TEXT NOT NULL,
    provider_id     TEXT NOT NULL,          -- qq / 163 / gmail / outlook / custom
    auth_type       TEXT NOT NULL,          -- password / oauth2
    imap_host       TEXT NOT NULL,
    imap_port       INTEGER NOT NULL,
    imap_tls        TEXT NOT NULL,          -- tls / starttls
    smtp_host       TEXT NOT NULL,
    smtp_port       INTEGER NOT NULL,
    smtp_tls        TEXT NOT NULL,
    proxy_mode      TEXT NOT NULL DEFAULT 'direct', -- direct / system / custom
    proxy_url       TEXT,                   -- socks5://127.0.0.1:7890
    sync_days       INTEGER NOT NULL DEFAULT 90,    -- 0 表示全部
    secret_ref      TEXT NOT NULL,
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL
);

-- 2. 文件夹表
CREATE TABLE folders (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    remote_name     TEXT NOT NULL,
    display_name    TEXT NOT NULL,
    role            TEXT,                   -- inbox / sent / drafts / trash / junk / archive / custom
    uid_validity    INTEGER,
    highest_modseq  INTEGER,
    last_synced_uid INTEGER DEFAULT 0,
    unread_count    INTEGER NOT NULL DEFAULT 0,
    UNIQUE(account_id, remote_name)
);

-- 3. 邮件元数据主表（列表渲染、线程聚合、稍后处理全部命中此表）
CREATE TABLE messages (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    folder_id       TEXT NOT NULL REFERENCES folders(id) ON DELETE CASCADE,
    remote_uid      INTEGER NOT NULL,
    message_id_hdr  TEXT,                   -- RFC 5322 Message-ID
    in_reply_to     TEXT,
    references_hdr  TEXT,
    thread_key      TEXT NOT NULL,          -- 会话聚合键
    subject         TEXT NOT NULL DEFAULT '',
    from_name       TEXT NOT NULL DEFAULT '',
    from_addr       TEXT NOT NULL,
    to_json         TEXT NOT NULL DEFAULT '[]',
    cc_json         TEXT NOT NULL DEFAULT '[]',
    snippet         TEXT NOT NULL DEFAULT '',
    sent_at         INTEGER NOT NULL,       -- Unix 秒级时间戳
    received_at     INTEGER NOT NULL,
    is_read         INTEGER NOT NULL DEFAULT 0,
    is_starred      INTEGER NOT NULL DEFAULT 0,
    is_set_aside    INTEGER NOT NULL DEFAULT 0, -- 本地“稍后处理/置顶待办”
    set_aside_at    INTEGER,
    set_aside_note  TEXT,
    has_attachments INTEGER NOT NULL DEFAULT 0,
    body_synced     INTEGER NOT NULL DEFAULT 0, -- 0=仅头元数据, 1=已拉取正文
    otp_code        TEXT,                   -- 若提取到验证码则缓存，便于列表高亮/一键复制
    size_bytes      INTEGER NOT NULL DEFAULT 0,
    UNIQUE(folder_id, remote_uid)
);

-- 4. 邮件正文表（与主表分离，避免扫列表时读入大文本页）
CREATE TABLE message_bodies (
    message_id      TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    text_plain      TEXT,
    html_sanitized  TEXT,                   -- 预清洗后的安全 HTML 或 blob 路径指针
    raw_eml_blob    TEXT,                   -- 原始 RFC 5322 .eml 本地缓存路径（可按 LRU 清理）
    has_remote_imgs INTEGER NOT NULL DEFAULT 0
);

-- 5. 附件索引表（附件本体按需流式下载到 blobs/）
CREATE TABLE attachments (
    id              TEXT PRIMARY KEY,
    message_id      TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    part_id         TEXT NOT NULL,          -- IMAP MIME Section 编号，用于按需下载
    filename        TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    content_id      TEXT,                   -- 内联图片 cid: 引用
    size_bytes      INTEGER NOT NULL,
    is_inline       INTEGER NOT NULL DEFAULT 0,
    local_blob_path TEXT                    -- NULL 表示尚未下载到本地
);

-- 6. 发信撤回与重试队列
CREATE TABLE outbox_queue (
    id              TEXT PRIMARY KEY,
    account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL UNIQUE,   -- 生成的 Message-ID
    raw_rfc5322_blob TEXT NOT NULL,         -- 落盘待发送邮件原文路径
    recipients_json TEXT NOT NULL,
    status          TEXT NOT NULL,          -- pending_undo / queued / sending / retry_wait / sent / failed / cancelled
    send_after_at   INTEGER NOT NULL,       -- 5秒撤回缓冲截止时间
    retry_count     INTEGER NOT NULL DEFAULT 0,
    last_error      TEXT,
    created_at      INTEGER NOT NULL
);

-- 7. 隐私防追踪：已信任发件人/域名白名单
CREATE TABLE trusted_senders (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    match_type      TEXT NOT NULL,          -- email / domain
    match_value     TEXT NOT NULL UNIQUE,
    created_at      INTEGER NOT NULL
);
```

### 5.3 零额外内存的中文 + 英文全文搜索（FTS5）

为了不引入几十 MB 的中文分词词典库（如 Jieba / ICU），采用 SQLite 3.34+ 原生内置的 **`trigram` 分词器**：

```sql
CREATE VIRTUAL TABLE messages_fts USING fts5(
    subject, from_name, from_addr, snippet, text_plain,
    content='', tokenize='trigram'
);
```

- **优势**：零外部词典、几乎零额外内存占用，原生支持中英文任意连续 3 字符以上子串的毫秒级索引检索（如搜“报销单”、“验证码”、“GitHub”）。
- **短词补齐策略**：当用户输入 1–2 个汉字（如搜“发票”）时，`trigram` 索引不触发，查询层自动回退到带 `received_at DESC` 索引的轻量 `LIKE` 范围扫描（优先扫描标题/发件人/摘要，毫秒级返回）。

### 5.4 凭据与隐私安全

- **标准版**：通过 Windows 原生 **Credential Manager**（`CredWriteW` / `CredReadW`）存储密码、授权码及 OAuth2 `refresh_token` / `access_token`。
- **便携版**：通过 Windows **DPAPI**（`CryptProtectData`）加密序列化到 `.\data\secrets.dpapi`（绑定当前 Windows 用户密钥，杜绝明文泄露；跨电脑迁移时提示重新验证密码/授权即可，其他邮件缓存完全保留）。

---

## 6. V1 特色核心功能详细设计

### 6.1 本地正则验证码提取 & 一键复制（0 AI 成本）

1. **触发时机**：新邮件到达 Daemon 且收到时间在 15 分钟内，仅解析标题与纯文本前 1500 字符（耗时 < 1ms）。
2. **两阶段高准确率规则引擎**（规则外置为 `otp-rules.json` 可热扩展）：
   - **关键词门控**：匹配中英文上下文词（如 `验证码`、`校验码`、`动态码`、`安全码`、`登录码`、`verification code`、`OTP`、`passcode`、`one-time`、`security code`）。
   - **候选抽取与去误报打分**：抓取关键词前后 40 字符内的 `4–8` 位纯数字或字母数字组合，自动排除年份（`2024–2030`）、日期、金额、手机号/订单号（>8 位连续数字）及 HTML 颜色码（`#123456`）。
3. **交互闭环**：
   - Windows 原生 Toast 弹窗标题直接展示：`[验证码: 849201] 来自 GitHub`，并提供两个原生按钮：**“复制验证码”**（点一下直接写入系统剪贴板，不拉起主窗口，保持后台 2–4 MB！）与 **“查看邮件”**。
   - 可选开关：“收到验证码自动复制到剪贴板”（默认关闭，防止覆盖用户正在复制的内容）。

### 6.2 隐私防追踪与安全 HTML 渲染管线

1. **后端预清洗（Rust `ammonia`）**：彻底剔除 `<script>`、`<iframe>`、`<object>`、`<embed>`、`on*` 内联事件与危险 `javascript:` 协议。
2. **远程资源与追踪像素拦截**：
   - 扫描 `<img src="http...">`、CSS `url(...)`、`<link>` 等外链资源；对 `width/height <= 2px` 或匹配常见追踪域名/路径的像素图直接标记为**已拦截追踪器**。
   - 若发件人不在 `trusted_senders` 中，默认将所有外部 `src` 重写为 `data-blocked-src`（**零网络请求发出**），正文顶部展示清爽提示条：`已拦截 X 张远程图片与 Y 个追踪像素 [加载本次图片] [始终信任此发件人]`。
3. **前端渲染沙箱**：在独立 `<iframe sandbox="allow-popups allow-popups-to-escape-sandbox">` + 严格 CSP（`default-src 'none'; img-src data: cid: blob:; style-src 'unsafe-inline';`）中渲染邮件 HTML，所有超链接点击交由系统默认浏览器打开并做钓鱼域名提示。

### 6.3 “稍后处理 / 置顶待办”（Set Aside）

- 纯本地数据库标记（`is_set_aside = 1` + 可选简短备注 `set_aside_note`），不创建或修改远端 IMAP 文件夹，避免污染公司在用的邮箱目录。
- 左侧导航栏独立展示 **“稍后处理”** 快捷入口与未完成计数徽标；在邮件列表悬停或快捷键（如 `L`）一键加入/完成。

### 6.4 一键导出单封 / 批量 `.eml` 归档

- **单封导出**：优先直接拷贝 `blobs/` 中已缓存的原始 RFC 5322 `.eml` 文件；若本地尚未缓存原文，由 Daemon 按需发起 `UID FETCH <uid> BODY.PEEK[]` 流式写入用户选定路径（命名格式：`YYYYMMDD_HHMMSS_<清理后主题>.eml`）。
- **批量导出**：列表支持多选（`Shift` / `Ctrl`），一键导出到目标文件夹（或打包单个 `.zip`），带实时进度条与取消能力，全程流式写盘不爆内存。

### 6.5 会话线程聚合算法

- **核心规则**：按 RFC 5322 `References` 与 `In-Reply-To` 链条将相关 `Message-ID` 归入同一 `thread_key`；若部分老旧邮件缺失引用头，则在 30 天窗口内按“去除 `Re:` / `Fwd:` / `回复:` / `转发:` 前缀后的规范化主题 + 参与人交集”兜底归并。
- **双模式自由切换**：列表查询层根据设置切换 `GROUP BY thread_key`（会话聚合）或直接按 `messages` 行展示（单封平铺）。

---

## 7. 双进程 IPC 通信协议规范

### 7.1 传输通道与单实例控制

- **通道地址**：Windows Named Pipe `\\.\pipe\SeeYouMail-IPC-<CurrentUserSID>`（绑定当前用户 SID 与默认 DACL，仅本用户进程可连接，防止提权与多用户串扰）。
- **单实例互斥锁**：Daemon 启动时申请全局互斥体 `Local\SeeYouMail-Daemon-SingleInstance`；用户再次双击桌面图标时，启动器检测到 Daemon 已存在，直接向 Pipe 发送 `window.show_or_focus` 指令后立刻退出。
- **消息帧格式**：`[4 字节小端 u32 长度][UTF-8 JSON-RPC 2.0 载荷]`。

### 7.2 核心 RPC 接口清单

| 方向 | 方法名 | 说明 |
| :--- | :--- | :--- |
| UI → Daemon | `ui.hello` / `ui.heartbeat` | 注册活跃前台连接，重置/上报 30s 销毁状态 |
| UI → Daemon | `account.add` / `account.test` / `account.update_proxy` / `account.remove` | 账号增删改与连接测试 |
| UI → Daemon | `oauth.start` | 启动本地回调监听并返回授权 URL |
| UI → Daemon | `sync.trigger` / `sync.fetch_body` / `sync.download_attachment` | 手动触发同步、老邮件按需拉正文、附件按需下载 |
| UI → Daemon | `message.mark_read` / `message.toggle_star` / `message.move` / `message.delete` | 乐观更新本地 DB + 后台异步回写 IMAP 远端 |
| UI → Daemon | `message.set_aside` / `sender.trust` | 纯本地操作：稍后处理与放行远程图白名单 |
| UI → Daemon | `outbox.enqueue` / `outbox.undo` / `outbox.retry` | 发信入队（5s 撤回）、撤销发送、手动重试 |
| UI → Daemon | `export.eml` | 导出单封或批量 `.eml` |
| Daemon → UI | `event.new_mail` / `event.sync_progress` / `event.outbox_status` / `event.otp_detected` | 实时事件推送，驱动前端局部刷新 |

---

## 8. 前台 UI 视觉与交互设计规范

### 8.1 整体视觉语言（对标 MailX / Apple Mail）

- **布局结构**：经典现代三栏布局（支持拖拽调整栏宽并记忆）：
  1. **左栏（导航栏，~210px）**：Windows 11 启用原生 **Mica（云母）** 半透明背景质感（Windows 10 自动降级为细腻灰白/深炭纯色）；顶部“写邮件”主按钮，中部为“统一收件箱 / 稍后处理 / 星标 / 已发送 / 草稿箱”，下方按账号折叠展示文件夹树与代理/同步状态指示灯。
  2. **中栏（邮件列表，~320px）**：基于 `@tanstack/react-virtual` 实现虚拟滚动（5 万封邮件同样 60fps）；顶栏内置全局搜索框（`Ctrl+K` 聚焦）、筛选切换（全部/未读/含附件）及“会话/单封”与“舒适/紧凑”快捷开关。
  3. **右栏（阅读与回复区，自适应）**：会话对话流折叠展开、防追踪提示条、附件卡片栏（点击流式下载并调用系统默认程序打开）、验证码悬浮复制胶囊、底部快捷回复与完整富文本编辑器。
- **主题系统**：浅色 / 深色 / 跟随 Windows 系统主题；使用 Tailwind CSS 变量 + `shadcn/ui` 组件体系，克制留白与清晰排版层次。
- **富文本写信**：采用精简版 **TipTap**（仅加载标题、粗斜体、列表、引用、链接、表格、内联图片粘贴 `cid:` 扩展），严禁引入重型编辑器插件。
- **高频快捷键**：`C` 写邮件、`R` 回复、`A` 全部回复、`F` 转发、`E` 归档、`L` 稍后处理、`S` 星标、`Delete` 删除、`J/K` 上下切换、`Ctrl+K` 搜索。

---

## 9. 分发打包、开机自启与免费更新

1. **双形态产物**：
   - **标准安装版（NSIS `.exe`）**：安装向导支持勾选“开机静默启动到托盘”；若用户系统缺失 WebView2（极少数老版 Win10），自动调用微软官方常青版引导安装，安装包本体不含 Chromium。
   - **绿色便携版（`.zip`）**：内含 `seeyoumail-daemon.exe`、`seeyoumail-ui.exe` 与空标记文件 `portable.flag`，解压即用，零注册表残留。
2. **开机静默自启**：
   - 仅写入当前用户注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`：`"<install_dir>\seeyoumail-daemon.exe" --silent`。
   - 开机仅启动 2–4 MB 的守护进程，**绝不在开机时偷偷拉起 WebView2 前台进程**。
3. **零服务器免费自动更新**：
   - 通过 **GitHub Releases** 托管安装包与静态 `latest.json`（含版本号、更新日志、下载地址、SHA-256 校验值）。
   - 仅在用户打开前台窗口且距上次检查超过 24 小时（或手动点击“检查更新”）时发起一次 HTTPS 检查，后台待机零请求。

---

## 10. 开发里程碑（M0 – M5）与环境准备

### 10.1 分阶段交付计划

| 里程碑 | 核心交付目标 | 阶段验收标准 |
| :--- | :--- | :--- |
| **M0：双进程骨架与内存红线实测** | 搭建 Cargo + pnpm Monorepo；实现 `seeyoumail-daemon`（Win32 托盘 + Named Pipe + SQLite 512KB 限额 + `EmptyWorkingSet`）与 `seeyoumail-ui`（Tauri 2 + Mica + React 三栏空壳 + 30s 延迟销毁） | **硬性过关**：关闭窗口 30s 后任务管理器实测 `seeyoumail-daemon.exe` 私有工作集 **≤ 5 MB**，前台进程完全退出 |
| **M1：核心 IMAP / SMTP 与渐进同步** | 接入预设配置（含 163 `IMAP ID` 适配）、90 天渐进同步、`IMAP IDLE` 实时收信、MIME 解析、基础 SMTP 发信与本地 FTS5 搜索 | QQ / 163 账号成功收发邮件，收新信触发 Toast 通知，搜 1 万封邮件 < 50ms |
| **M2：OAuth2、独立代理与发信队列** | 完成 Gmail / Outlook OAuth2（PKCE + `XOAUTH2` + 自动续期）、按账号独立 SOCKS5/HTTP 代理、5 秒撤回与断网重试发信队列 | Gmail 经本地代理 OAuth2 收发通畅，国内邮箱同时直连；断网发信连网后自动补发 |
| **M3：高颜值 UI、安全渲染与富文本** | 完整三栏视觉打磨（浅/深/Mica、会话聚合/单封、舒适/紧凑密度）、防追踪沙箱 HTML 渲染、TipTap 富文本写信、流式附件收发 | 复杂商业 HTML 邮件完美渲染且零外链追踪泄露；列表万封邮件丝滑滚动 |
| **M4：效率特色功能收官** | 本地正则验证码提取 + Toast 一键复制、“稍后处理”待办视图、单封/批量 `.eml` 导出、凭据保险库/DPAPI 便携模式完善 | 收到验证码邮件无需开窗即可从通知一键复制；便携目录拷到新位置正常读取 |
| **M5：双形态打包与压测发布** | NSIS 安装包 + 便携 ZIP 构建、开机静默自启、GitHub Releases 更新检测、72 小时后台挂机内存防泄漏压测、`LICENSE`/`NOTICE` 合规检查 | 挂机 72 小时后台稳定 **2–5 MB** 无上涨，生成正式 V1.0.0 发行包 |

### 10.2 本机开发环境准备（基于当前环境实测）

当前电脑已就绪：**Node.js v24.18.0**、**npm 11.16.0**、**Git 2.54.0**。开工 M0 前仅需补齐以下 3 项：

1. **安装 Rust 工具链（`rustup`）**：前往 [rustup.rs](https://rustup.rs/) 下载并运行 `rustup-init.exe`（默认选择 `x86_64-pc-windows-msvc`）。
2. **确认 MSVC C++ 构建工具**：若电脑尚未安装 Visual Studio Build Tools，安装时勾选 **“使用 C++ 的桌面开发”**（含 Windows 10/11 SDK），供 Rust 与 Windows API 编译链接。
3. **启用 `pnpm`**：在终端运行 `corepack enable` 或 `npm install -g pnpm`。
