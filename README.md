# AssocSnap

<p align="center">
  <img src="assets/app-icon.png" width="120" alt="AssocSnap 图标">
</p>

[![构建与测试](https://github.com/Jie795/assocsnap/actions/workflows/ci.yml/badge.svg)](https://github.com/Jie795/assocsnap/actions/workflows/ci.yml)
[![最新版本](https://img.shields.io/github/v/release/Jie795/assocsnap?label=最新版本)](https://github.com/Jie795/assocsnap/releases/latest)
[![许可证](https://img.shields.io/github/license/Jie795/assocsnap)](LICENSE)
![平台](https://img.shields.io/badge/%E5%B9%B3%E5%8F%B0-Windows%2010%20%2F%2011%20x64-0078D6)

**AssocSnap** 是一款 Windows 桌面工具，用来管理常用扩展名的「默认打开方式」：先记录一份基准快照，之后无论是系统更新、误操作还是第三方软件抢占关联，都可以一键还原到快照里的状态。

无服务、无常驻后台进程、单 exe 便携运行；启动即扫描，遇到被系统保护的关联会标记为「已锁定」并跳过，绝不假装修改成功；需要时可用显式「强制」删除重建 `UserChoice` 后写入。

![AssocSnap 主界面](screenshots/gui-main.png)

![应用内「打开方式」选择器](screenshots/open-with.png)

| 快照管理 | 从系统导入 |
| --- | --- |
| ![快照管理](screenshots/snapshots.png) | ![从系统导入](screenshots/import.png) |

## 下载与安装

到 [Releases](https://github.com/Jie795/assocsnap/releases/latest) 下载最新的 `assocsnap-<版本>-windows-x64.zip`，解压得到单个 `assocsnap.exe`即可运行，无需安装、不需要管理员权限。

- **系统要求**：Windows 10（1809 及以上）或 Windows 11，x64；
- **校验下载**：同目录提供 `.sha256` 文件，可用 `Get-FileHash .\assocsnap-*.zip -Algorithm SHA256` 比对；
- **首次运行**：exe 未做代码签名，SmartScreen 可能提示“已保护你的电脑”，点「更多信息 → 仍要运行」即可；
- **卸载**：删除 exe 与数据目录（exe 同目录，或 `%APPDATA%\AssocSnap`）即可，不写系统服务、不留后台进程。

## 特性

- **应用内「打开方式」选择器**：行内点 `打开方式…` 会弹出本程序自己的候选窗口（不再把用户丢到系统「默认应用」设置页）。候选来自注册表中该扩展名已登记的 ProgId、`OpenWithList` 最近使用、`Applications` 声明，并解析资源名（如 `@wmploc.dll,-102`）与路径含空格的命令行；列表带过滤框、当前项标记与 `浏览…` 兜底，选中后直接写入关联并自动回读校验。
- **多快照管理**：`快照管理…` 支持新建、切换基准、重命名/备注、删除与载入历史版本；`新建快照` 仍是最快的“把当前状态定基准”入口，旧快照自动归档到 `snapshots/`。
- **分类筛选 + 勾选批量**：内置文本与配置、代码与脚本、图片、视频、音频、文档与表格、压缩包、自定义 8 类；支持搜索、`仅看已变更`、`仅看已锁定`、按状态排序、表头复选框一键全选/取消全选，以及按分类或勾选批量指定同一程序。
- **当前 / 快照 并列对比**：主列表把「当前程序」与「快照基准」分成两列，逐行给出 `已同步 / 已变更 / 已锁定 / 未入快照`，一眼看出哪一项被改过、被谁改的。
- **快照恢复 + 回滚备份**：`一键恢复快照…` 只还原变更项，恢复前自动写出 `backup_before_restore.json` 并广播 `SHChangeNotify(SHCNE_ASSOCCHANGED)`。
- **从系统导入**：`从系统导入…` 把系统里已注册、但还没纳入受管列表的扩展名批量加入，可选择只导入有默认关联的项。
- **锁死项只读提示 + 显式强制**：启动与恢复时检测 `UserChoice` 是否受保护（UCPD 驱动、键权限），受保护项标记 `已锁定`，批量应用与恢复时自动跳过并计入跳过明细；确实要改写时可在该行点 `强制`，先弹窗说明代价，再删除并重建 `UserChoice` 写入合法校验哈希（会清空该扩展名的“打开方式”历史，系统更新或重启后可能再次加锁）。
- **程序路径自动定位**：快照或批量规则中的 `.exe` 在新机器/换盘符后失效时，按 `缓存路径 → PATH → 注册表 App Paths → 常见安装目录` 依次查找；找不到时提示该项需要手动选择。
- **文字都能选中、到处都能复制**：表格、对话框与状态栏里的文字都可用鼠标拖选，`Ctrl+C` 直接进剪贴板；扩展名、当前程序、快照基准、状态文字、快照卡片、打开方式候选都支持右键菜单复制；勾选多行后点 `复制所选` 可把整批导出为制表符分隔的文本（可直接粘贴进 Excel）。

## 界面与操作

| 区域 | 说明 |
| --- | --- |
| 顶部栏 | `刷新`、`数据目录`、`说明`；搜索框；分类下拉（含每类计数）；`仅看已变更`、`仅看已锁定`、`按状态排序`；`显示 x / 共 y`（全选/取消全选由表头复选框完成） |
| 操作行 | `一键恢复快照…`、`批量应用到已勾选项…`、`新建快照…`、`快照管理…`、`从系统导入…`、`添加扩展名`（选择分类后回车或点「添加」） |
| 主列表 | 勾选框、扩展名、分类（**右键可更改分类**）、状态、当前程序、快照基准、操作（`打开方式…` / `恢复` 或 `强制` / `×` 移除）。当前程序与快照基准列悬停可看完整 `.exe` 路径与 ProgId |
| 底部状态栏 | 总数、锁定/变更/未入快照统计、最近一条操作结果、当前基准快照与时间、任务进度、`打开数据目录` |

`×` 只是把扩展名从受管列表移除，不会修改系统关联。

### 锁定与强制写入

被 UCPD（Windows 用户选择保护驱动）或键权限保护的扩展名会显示 `已锁定`。批量应用与一键恢复会自动跳过它们；确实要改写时，点该行的 `强制`：

| 已锁定行 | 强制确认 |
| --- | --- |
| ![锁定行](screenshots/force-1.png) | ![强制确认](screenshots/force-2-confirm.png) |

确认后程序会删除该扩展名的 `UserChoice` 再按快照重建（新键继承父键权限，可写入合法校验哈希），完成后回读校验并重扫：

![强制写入成功](screenshots/force-3-done.png)

代价：该扩展名的“打开方式”历史会清空；UCPD 可能在数秒内或系统重启后重新加锁，需要再次强制。

### 选中与复制

表格、对话框、状态栏的文字都能拖选，`Ctrl+C` 直接复制；右键菜单可复制扩展名、当前程序、快照基准、状态与候选程序；勾选多行后点 `复制所选` 导出制表符分隔文本：

| 选中行 | 拖选文字 |
| --- | --- |
| ![选中行](screenshots/gui-selected.png) | ![拖选](screenshots/select-drag.png) |

## 数据文件

数据目录优先使用 exe 所在目录（便携模式），若不可写则回退到 `%APPDATA%\AssocSnap`（`--dump-locked` 与 `--selftest` 会打印实际路径）：

| 文件 | 作用 |
| --- | --- |
| `config.json` | 受管扩展名、分类、已记住的程序库 |
| `snapshot.json` | 当前生效的快照（含 `id`、名称、备注、作用范围与条目） |
| `snapshots/<id>.json` | 全部快照版本，`快照管理…` 里切换基准即改 `snapshot.json` 指向 |
| `backup_before_restore.json` | 每次「一键恢复快照」前的回滚备份 |
| `permissions_snapshot.json` | `--dump-locked` 导出的「已锁定」清单（含检测方法与 UCPD 状态） |
| `selftest.log` | `--selftest` 的完整自检日志 |

## 命令行

```text
assocsnap                 启动图形界面（默认）
assocsnap --selftest      注册表自检：哈希校验、写入-回读、应用→快照→恢复 端到端；日志写入数据目录
assocsnap --dump-locked   扫描受管扩展名，输出数据目录下的 permissions_snapshot.json 后退出
assocsnap --force-probe .mkv         受保护关联探测：强制写入 notepad.exe 并回读校验，随后回滚原值
assocsnap --force-apply .mkv <exe>   对受保护关联执行强制写入（删除并重建 UserChoice）
assocsnap --help          帮助
```

`--selftest` 是验证写入链路最可靠的方式：它会用系统现有的全部 `UserChoice` 记录逐条重算哈希并比对（本次实测 150/150 一致），再以一次性测试 ProgId 做真实写入与回读，最后在临时数据目录里跑一遍「批量应用 → 新建快照 → 一键恢复」，确认回滚结果与回滚备份都符合预期，结束后清理测试痕迹。

## 构建

需要 Rust 1.95+（本机验证于 1.100）与 Windows 10/11：

```powershell
cargo build --release      # 产物：target\release\assocsnap.exe
cargo test                 # 单元测试
```

调试构建支持 `ASSOCSNAP_DEBUG_WINDOW=openwith:.pdf|snapshots|import`，启动后自动打开对应窗口，便于截图与回归检查（release 构建不生效）。

## 自动发布

仓库内置两条 GitHub Actions 工作流（位于 `.github/workflows/`）：

| 工作流 | 触发 | 作用 |
| --- | --- | --- |
| `ci.yml` 构建与测试 | push 到 `main`、Pull Request、手动 | `cargo fmt --check`、`cargo build`、`cargo test`、`cargo build --release` |
| `release.yml` 发布到 Releases | 推送 `v*` 标签、手动指定标签 | 在 `windows-latest` 上编译 release、跑 `--selftest`（失败不阻断）、打包 zip 与 `.sha256`、自动生成更新说明并上传到 Releases |

发版流程：更新 `Cargo.toml` 版本号与 `CHANGELOG.md`，提交后打标签推送即可：

```powershell
git tag v0.1.1
git push origin v0.1.1
```

几分钟后 [Releases](https://github.com/Jie795/assocsnap/releases) 页面会出现 `assocsnap-0.1.1-windows-x64.zip` 与校验和文件。

## 图标

应用图标由 [`scripts/make_icon.py`](scripts/make_icon.py) 生成：

```powershell
python scripts/make_icon.py   # 需要 Pillow
```

会输出 `assets/app-icon.png`（1024×1024）、`assets/app-icon.ico`（16–256 多尺寸）、`assets/app-icon-64.rgba`（窗口/任务栏用）与 `assets/repo-social.png`（仓库社交预览图）。`build.rs` 在构建时把 ICO 与版本信息嵌入 exe，运行时再通过 `ViewportBuilder::with_icon` 设置窗口图标。

## 文档

| 文档 | 内容 |
| --- | --- |
| [开发文档.md](开发文档.md) | 需求拆解、界面结构、实现细节与验证方式 |
| [改造需求文档.md](改造需求文档.md) | 多快照、打开方式选择器、复制、强制写入等改造项 |
| [CHANGELOG.md](CHANGELOG.md) | 版本变更记录 |

## 实现要点

默认打开方式写入遵循 Windows 的 `UserChoice` 规则：写 `HKCU\...\FileExts\<ext>\UserChoice` 的 `ProgId` 与 `Hash`，其中 `Hash` 是 `扩展名 + 用户 SID + ProgId + 时间戳 + 常量盐` 按 Mozilla 公开算法计算的 MD5 派生值，时间戳取自该键的 LastWriteTime（秒与毫秒清零）。写入后立刻回读校验，若跨分钟导致系统重算时间戳使哈希失效，会把该项记为失败而不是假成功。修改完成后调用 `SHChangeNotify(SHCNE_ASSOCCHANGED)` 让资源管理器重新读取关联。

「打开方式」不再调用 `SHOpenWithDialog`：Windows 10 起该系统对话框只能跳转「设置 > 应用 > 默认应用」，无法直接选择程序。本程序改为自己枚举候选（`openers_for`）并直接写 `UserChoice`，候选的展示名会解析 `@dll,-id` 资源字符串，命令行解析能正确处理未加引号且路径含空格的写法，并展开 `%SystemRoot%` 等环境变量。

## 目录结构

```
assocsnap/
├── .github/workflows/   # ci.yml（构建测试）、release.yml（打标签自动发版）
├── assets/              # 应用图标（PNG / 多尺寸 ICO / 窗口用 RGBA）与社交预览图
├── screenshots/
├── scripts/
│   └── make_icon.py     # 生成 assets/ 下的图标资源
├── src/
│   ├── main.rs          # 启动 GUI、命令行参数、panic/自检日志
│   ├── model.rs         # 分类、扩展名条目、快照（含多版本元信息）、候选程序与状态枚举
│   ├── storage.rs       # config.json / snapshot.json / snapshots/ 多版本 / 回滚备份
│   ├── scanner.rs       # 扫描当前关联、识别锁定状态、应用与恢复、强制恢复
│   ├── locator.rs       # 自动定位 .exe 路径与缓存
│   ├── registry_ops.rs  # 读写关联、UserChoice 哈希、候选程序枚举、强制写入、SHChangeNotify
│   └── ui.rs            # eframe/egui 界面：主表格、打开方式选择器、快照管理、从系统导入
├── build.rs             # 把图标与版本信息嵌入 exe
├── Cargo.toml
├── Cargo.lock
├── CHANGELOG.md
├── LICENSE
├── README.md
├── 开发文档.md
├── 改造需求文档.md
└── config.example.json
```

界面使用 `eframe 0.38`（glow 后端）+ `egui_extras 0.38` 的 `TableBuilder` 渲染主列表：表头灰带、斑马纹、选中行浅蓝底、悬停行浅灰底，列宽随窗口自适应（「快照基准」列吸收剩余宽度，操作列固定宽度避免按钮被裁剪）。

## 免责声明

本工具会修改当前用户的注册表关联项（`HKCU` 下的 `Explorer\FileExts`、`Software\Classes`）。请先点「新建快照」再批量修改；企业/受管设备上的策略项可能无法修改，程序会如实提示而不是绕过限制。

## 许可证

以 [MIT 许可证](LICENSE) 发布，可自由使用、修改与再分发。

## 参与贡献

欢迎提交 Issue 与 Pull Request。提 PR 前请确保：

```powershell
cargo fmt --all
cargo test
cargo build --release
```

都通过（CI 也会跑同样三项），并在 `CHANGELOG.md` 里补一条变更记录。
