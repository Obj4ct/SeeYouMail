<div align="center">

<img src="assets/icons/seeyoumail.svg" alt="SeeYouMail Logo" width="96" height="96" />

# SeeYouMail（思邮）

**极简纯净、高颜值、后台常驻内存 ≤ 5 MB 的本地优先桌面邮箱客户端**

[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078D6.svg)](#)
[![Backend](https://img.shields.io/badge/Daemon-Rust_≤_5MB-emerald.svg)](#核心性能指标)
[![Frontend](https://img.shields.io/badge/UI-Tauri_2_+_React-0EA5E9.svg)](#)

**简体中文** · [English](README.en.md)

</div>

---

## ✨ 产品定位

**SeeYouMail（思邮）** 是一款完全免自建服务器、无付费 AI 依赖、专为桌面效率打造的现代邮箱客户端。采用**冷热双进程分离架构**，同时兼顾极致轻盈与现代颜值：

- **🪶 后台极致轻盈**：纯 Rust 原生守护进程 `seeyoumail-daemon.exe` 驻留系统托盘，零浏览器内核常驻，实测后台私有内存仅 **2.4 – 3.5 MB**。
- **🪟 前台通透高颜值**：按需启动的 Tauri 2 + React 前台窗口 `seeyoumail-ui.exe`，提供 **Windows 原生 Acrylic 透明毛玻璃外框**（滑块自由调节通透度）、纯白/深炭黑内页、深浅主题即时切换与沙箱安全 HTML 渲染；关闭窗口 30 秒后自动彻底销毁进程，UI 内存瞬间归零。

---

## 📊 核心性能指标（实测）

| 指标项 | V1 验收红线 | 当前实测表现 |
| :--- | :--- | :--- |
| 后台常驻内存（Private Memory） | ≤ 5 MB | **2.4 – 3.5 MB** |
| 后台待机 Working Set | — | **~2.3 MB（裁剪后）** |
| 双进程 Release 总体积 | ≤ 15 MB | **9.80 MB**（Daemon `4.47 MB` + UI `5.33 MB`） |
| 后台待机 CPU | < 0.1% | **~0%** |
| 本地全文搜索 | ≤ 100ms（5 万封） | SQLite FTS5 `trigram` + 短词 `LIKE` 回退 |

---

## 🚀 V1 核心特性

- **🔌 零成本直连**：纯本地直连邮件服务器，支持 **IMAP（含 RFC 2971 `IMAP ID` 兼容网易 163/126）+ SMTP**，覆盖 QQ、163/126、阿里/腾讯企业邮、Gmail、Outlook、iCloud 等主流邮箱。
- **🔐 完整登录体系**：支持账号密码 / 授权码，以及 **Gmail / Outlook OAuth 2.0**（RFC 8252 PKCE 本地回环授权 + `XOAUTH2` + 自动静默续期）。
- **🌐 按账号独立代理**：每个账号独立配置 `Direct / System / Custom (SOCKS5 / HTTP)` 代理策略（例如 Gmail 走代理、国内邮箱直连）。
- **⚡ 本地正则验证码提取**：新邮件到达自动识别中英文验证码，Windows 原生 Toast 通知直接附带 **「复制验证码」** 按钮（不拉起主窗口，0 AI 成本）。
- **🛡️ 隐私防追踪与安全渲染**：Rust `ammonia` 预清洗 + `<iframe sandbox>` 严格 CSP，默认拦截追踪像素与外链图片，支持按发件人一键信任。
- **📤 可靠发信队列**：支持 **5 秒撤回发送** 与断网指数退避自动重试。
- **📌 效率工具**：本地 **「稍后处理 / 置顶待办」**（不污染远端邮箱）、单封 `.eml` 导出（原生弹窗选目录并自动定位）、设置内自由更改数据目录。
- **📦 双形态分发**：同时支持 **Windows 标准安装版（NSIS）** 与 **绿色便携版**（检测到 `portable.flag` 自动切换 `.\data\`，凭据使用 DPAPI 加密）。

---

## 🏗️ 架构概览

```text
E:\SeeYouMail\
├── crates/
│   ├── proto/       # Daemon <-> UI JSON-RPC 2.0 共享协议
│   ├── platform/    # Win32 原生托盘、Toast、Credential Manager / DPAPI、EmptyWorkingSet
│   ├── core/        # SQLite WAL + FTS5、IMAP/SMTP、MIME、OAuth2、代理、OTP、防追踪清洗
│   └── daemon/      # 独立轻量后台进程 seeyoumail-daemon.exe（零 UI 依赖）
├── apps/
│   └── desktop-ui/  # Tauri 2 + React + Tailwind 前台窗口 seeyoumail-ui.exe
├── assets/          # 图标、providers.json、otp-rules.json
├── docs/            # 架构与开发规范文档
└── packaging/       # NSIS 安装包与便携版构建脚本
```

---

## 🛠️ 构建与打包

需要 **Rust（`x86_64-pc-windows-msvc`）**、**MSVC Build Tools**、**Node.js** 与 **pnpm**。

```powershell
# 1. 安装前端依赖并构建前端
pnpm install
pnpm build:ui

# 2. 运行 Rust 单元测试
powershell -ExecutionPolicy Bypass -File scripts/with-msvc.ps1 test -p seeyoumail-proto -p seeyoumail-platform -p seeyoumail-core -p seeyoumail-daemon

# 3. 构建 Release 双进程（产物在 target\release\）
powershell -ExecutionPolicy Bypass -File scripts/with-msvc.ps1 build --release -p seeyoumail-daemon -p seeyoumail-ui

# 4. 打包便携版 ZIP（含 portable.flag）
powershell -ExecutionPolicy Bypass -File packaging/portable/build-portable.ps1
```

---

## 📚 文档索引

- 完整架构与工程开发规范：[docs/DEVELOPMENT_SPEC.md](docs/DEVELOPMENT_SPEC.md)
- English README：[README.en.md](README.en.md)

---

## 贡献指南

欢迎提交 Issue 与 Pull Request。

如果对你有用，请点一个 Star！

---

## 📄 开源协议与版权声明

Copyright © 2026 **素曜 (Suyao)**. All rights reserved.

本项目采用 **[Apache License 2.0](LICENSE)** 开源协议，详见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。

欢迎使用、修改与贡献；二开分发时请保留版权声明（**素曜**）与 `NOTICE` 文件，且未经授权不得使用“SeeYouMail / 思邮”官方商标名称作为产品标题。

---

## 给作者加鸡腿

| 微信 | 支付宝 |
| :---: | :---: |
| <img src="assets/donation/reward-wx.png" alt="微信赞赏码" width="216"> | <img src="assets/donation/reward-alipay.jpg" alt="支付宝赞赏码" width="196"> |
