<div align="center">

<img src="assets/icons/seeyoumail.svg" alt="SeeYouMail Logo" width="96" height="96" />

# SeeYouMail

**A minimal, modern, local-first desktop email client with ≤ 5 MB background RAM.**

[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/Platform-Windows_10%2F11_x64-0078D6.svg)](#)
[![Backend](https://img.shields.io/badge/Daemon-Rust_≤_5MB-emerald.svg)](#performance-benchmarks)
[![Frontend](https://img.shields.io/badge/UI-Tauri_2_+_React-0EA5E9.svg)](#)

[简体中文](README.md) · **English**

</div>

---

## ✨ Overview

**SeeYouMail** is a zero-server, zero-paid-AI desktop email client built for speed, privacy, and visual craft. Using a **dual-process cold/hot separation architecture**, it delivers both extreme background efficiency and a modern desktop UI:

- **🪶 Ultra-lightweight Daemon**: Pure Rust native daemon (`seeyoumail-daemon.exe`) runs in the system tray with zero WebView overhead — measured idle private memory is **2.4 – 3.5 MB**.
- **🪟 Modern Translucent UI**: On-demand Tauri 2 + React window (`seeyoumail-ui.exe`) featuring **native Windows Acrylic translucent glass frame** (adjustable via live slider), pure white / deep dark inner canvases, instant theme switching, and sandboxed HTML email rendering. Automatically exits 30 seconds after closing to return 100% of UI memory to the OS.

---

## 📊 Performance Benchmarks

| Metric | V1 Target SLA | Measured |
| :--- | :--- | :--- |
| Idle Daemon Private Memory | ≤ 5 MB | **2.4 – 3.5 MB** |
| Idle Daemon Working Set | — | **~2.3 MB (after trim)** |
| Combined Release Binary Size | ≤ 15 MB | **9.80 MB** (Daemon `4.47 MB` + UI `5.33 MB`) |
| Idle CPU Usage | < 0.1% | **~0%** |
| Local Full-Text Search | ≤ 100ms (50k emails) | SQLite FTS5 `trigram` + short-query `LIKE` fallback |

---

## 🚀 Key Features

- **🔌 Direct Protocol Support**: Local-first **IMAP (including RFC 2971 `IMAP ID` for NetEase 163/126) + SMTP** with built-in presets for QQ, 163/126, Aliyun/Tencent Enterprise Mail, Gmail, Outlook, iCloud, and custom servers.
- **🔐 Auth & OAuth 2.0**: Supports password / app authorization codes and **Gmail / Outlook OAuth 2.0** (RFC 8252 PKCE loopback flow + `XOAUTH2` + silent refresh).
- **🌐 Per-Account Proxy**: Configure `Direct / System / Custom (SOCKS5 / HTTP)` independently per account (e.g., proxy for Gmail while keeping domestic accounts direct).
- **⚡ Local Regex OTP Extraction**: Automatically extracts verification codes on incoming mail and shows a **Copy Code** button directly inside the native Windows Toast notification without waking the UI.
- **🛡️ Anti-Tracking & Sandboxed Rendering**: Rust `ammonia` HTML sanitizer + strict CSP `<iframe sandbox>` blocks tracking pixels and remote images by default, with one-click sender trust.
- **📤 Reliable Outbox Queue**: **5-second Undo Send** plus exponential backoff retries when offline.
- **📌 Productivity Tools**: Local **Set Aside** view, `.eml` export with native folder picker & auto-reveal, and customizable data directory in Settings.
- **📦 Dual Distribution**: **Standard Installer (NSIS)** and **Portable ZIP** (`portable.flag` switches storage to `.\data\` with Windows DPAPI-encrypted credentials).

---

## 🏗️ Repository Layout

```text
SeeYouMail/
├── crates/
│   ├── proto/       # Shared JSON-RPC 2.0 IPC protocol
│   ├── platform/    # Win32 tray, Toast notifications, CredMan/DPAPI, EmptyWorkingSet
│   ├── core/        # SQLite WAL + FTS5, IMAP/SMTP, MIME, OAuth2, proxy, OTP, sanitizer
│   └── daemon/      # Lightweight background binary seeyoumail-daemon.exe (zero UI deps)
├── apps/
│   └── desktop-ui/  # Tauri 2 + React + Tailwind foreground window seeyoumail-ui.exe
├── assets/          # App icons, providers.json, otp-rules.json
├── docs/            # Architecture & engineering specification
└── packaging/       # NSIS installer & portable build scripts
```

---

## 🛠️ Build & Package

Requires **Rust (`x86_64-pc-windows-msvc`)**, **MSVC Build Tools**, **Node.js**, and **pnpm**.

```powershell
# 1. Install dependencies & build frontend
pnpm install
pnpm build:ui

# 2. Run Rust unit tests
powershell -ExecutionPolicy Bypass -File scripts/with-msvc.ps1 test -p seeyoumail-proto -p seeyoumail-platform -p seeyoumail-core -p seeyoumail-daemon

# 3. Build Release binaries (output in target\release\)
powershell -ExecutionPolicy Bypass -File scripts/with-msvc.ps1 build --release -p seeyoumail-daemon -p seeyoumail-ui

# 4. Build Portable ZIP (includes portable.flag)
powershell -ExecutionPolicy Bypass -File packaging/portable/build-portable.ps1
```

---

## 📚 Documentation

- Development & Architecture Spec (Chinese): [docs/DEVELOPMENT_SPEC.md](docs/DEVELOPMENT_SPEC.md)
- 中文文档：[README.md](README.md)

---

## Contributing

Issues and Pull Requests are welcome.

If you find this project helpful, please give it a Star!

---

## 📄 License & Copyright

Copyright © 2026 **素曜 (Suyao)**. All rights reserved.

Licensed under the **[Apache License 2.0](LICENSE)**. See [LICENSE](LICENSE) and [NOTICE](NOTICE) for details.

Redistribution or derivative works must retain the copyright attribution (**素曜 / Suyao**) and the `NOTICE` file, and may not use the official "SeeYouMail / 思邮" brand name as the product title without prior authorization.

---

## Support the Author

| WeChat | Alipay |
| :---: | :---: |
| <img src="assets/donation/reward-wx.png" alt="WeChat Tip QR" width="216"> | <img src="assets/donation/reward-alipay.jpg" alt="Alipay Tip QR" width="196"> |
