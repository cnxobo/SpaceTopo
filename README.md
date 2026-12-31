<p align="center">
  <img src="assets/icon.png" width="96" height="96" alt="SpaceTopo" />
</p>

<h1 align="center">SpaceTopo</h1>

<p align="center">
  <strong>极速、清爽、专注分析的跨平台磁盘空间拓扑工具</strong><br />
  纯 Rust + GPUI 原生 GPU 渲染 · 支持 Windows (NTFS $MFT) 与 macOS (APFS 批量内核读取)
</p>

---

## 核心特性

- **秒级极速扫描**
  - **Windows**：直读 NTFS `$MFT` 主文件表（8 MiB 流水线 I/O + Rayon 多核并行解析），千万级文件十余秒出图；支持自动硬链接去重、真实簇占用计算与系统保留空间对账，非 NTFS 或未提权时自动降级并行遍历。
  - **macOS**：基于原生 `getattrlistbulk(2)` 批量元数据系统调用 + Rayon 多核并行遍历，内置 `(dev, inode)` 硬链接去重、iCloud 占位文件真实空间统计与 APFS Firmlink 防重复计入。
  - 支持**多磁盘合并扫描**与**会话级缓存**，扫过的磁盘随时秒开切换。

- **现代 GPU 空间地图（Treemap）**
  - 基于 Zed 开源框架 **GPUI** 原生 GPU 渲染，流畅缩放与交互；
  - 统一冷色语义配色，单击进入目录、右键菜单首项快速返回上级、滚轮动态调节展示层级（1–5 层），右上角可一键展开/收起「目录排行」。

- **大文件左筛右看**
  - 左侧直接展示 **扩展名 Top** 与 **文件年龄分布**（7 天内 / 1 个月 / 半年 / 1 年以上未动），点击即刻联动过滤右侧宽屏大文件列表，支持关键词与快捷预设（`>100MB` / `>1GB` / 视频 / 镜像压缩包 / 缓存日志）。

- **极速重复大文件查找**
  - 三阶段多核并发 BLAKE3 比对：默认 **极速 5 点采样模式**（首/25%/50%/75%/尾 80 KB 采样，大文件秒出），也支持切换为 **全量逐字节校验**；
  - 默认自动忽略 **Git Worktree** 目录内的文件并引导至专属页面处理，避免误删项目文件。

- **AI 时代专属：Git Worktree 空间审计（只读安全）**
  - 自动识别所有 Git 主仓库与其衍生的 Worktree（含 Codex / Claude / Cursor / Antigravity 等 AI Agent 创建的 Worktree 及跨盘引用）；
  - 采用主从分栏展示主仓库与 Worktree 占用对比，严格只读不直接删除——勾选后一键复制干净的 **AI 清理提示词**，交给你的 AI Agent 按 `git status` 检查后安全执行 `git worktree remove`。

- **单文件绿色运行**
  - Windows 版单个 `spacetopo.exe`（约 13 MB），零运行时依赖；
  - macOS 版为 Universal Binary（原生支持 Apple Silicon M 系列与 Intel）`.dmg`。

---

## 系统要求

- **Windows**：Windows 10 / Windows 11（64 位），支持 Direct3D 11；NTFS 极速模式需管理员权限（应用内一键触发 UAC），普通模式无需权限。
- **macOS**：macOS 12 Monterey 及以上（原生支持 Apple Silicon 与 Intel）；建议在系统设置中开启「完全磁盘访问权限」以获得完整系统目录统计。

---

## 本地构建

需要安装最新稳定版 [Rust 工具链](https://rustup.rs/)：

```bash
# 运行核心库测试
cargo test -p spacetopo-core

# 编译 Release 桌面端
cargo build --release -p spacetopo-ui

# 编译命令行基准工具
cargo build --release -p spacetopo-cli
```

构建产物位于：
- Windows：`target/release/spacetopo.exe`
- macOS：`target/release/spacetopo`（可执行 `./scripts/package-macos.sh` 打包为 `SpaceTopo.app` 与 `.dmg`）

---

## 自动发布（GitHub Actions）

仓库已内置 [`.github/workflows/release.yml`](.github/workflows/release.yml)：
- 手动运行 `Actions → Release SpaceTopo (Windows & macOS) → Run workflow` 即可同时构建 Windows `.exe` 与 macOS Universal `.dmg`；
- 推送版本标签（例如 `git tag v0.1.0 && git push origin v0.1.0`）会自动创建 GitHub Release 并附带双平台安装包。

---

## 目录结构

```text
SpaceTopo/
├── assets/                   # 应用图标 (icon.png / icon.ico)
├── crates/
│   ├── spacetopo-core/       # 跨平台核心：Arena DiskTree、Treemap 布局、过滤、重复检测、Git Worktree 分析
│   ├── spacetopo-win/        # Windows 引擎：NTFS $MFT 直读、并行遍历、卷枚举、回收站与 UAC
│   ├── spacetopo-mac/        # macOS 引擎：APFS getattrlistbulk 批量扫描、卷枚举、访达与废纸篓
│   ├── spacetopo-platform/   # 跨平台统一适配层
│   ├── spacetopo-cli/        # 命令行扫描与性能基准工具
│   └── spacetopo-ui/         # GPUI 原生桌面界面
├── scripts/
│   └── package-macos.sh      # macOS .app / .icns / .dmg 打包脚本
└── .github/workflows/
    └── release.yml           # Windows + macOS Universal 自动构建发布流水线
```
