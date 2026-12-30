# PDFRePWD

基于 **Rust + CPUI** 的 Windows 桌面工具，用于批量移除或设置 PDF、Word、Excel、PowerPoint 文档的**限制编辑密码**。

> PDFRePWD 处理的是文档的“限制编辑/限制修改”密码（owner / restriction password），**不处理打开文档所需的密码**。使用打开密码加密的文件无法直接处理，程序会给出明确提示。

## 功能特性

- **移除限制密码**：支持 `.pdf`、`.docx`、`.xlsx`、`.pptx`，批量处理，结果输出到源文件所在目录，文件名追加 `_removepwd`。
- **批量加密（设置限制密码）**：为文档设置限制编辑密码，输出文件追加 `_protected`。打开文档不需要密码，仅限制编辑/修改。
  - PDF：AES-256 加密（空用户密码 + 设置的限制密码），允许打印与复制，禁止修改、批注、填写表单和页面重组。
  - Word：写入 `w:documentProtection`（只读限制），SHA-512 强哈希（100000 次迭代）。
  - Excel：写入工作表 `sheetProtection` 与工作簿 `workbookProtection`（锁定结构），SHA-512 强哈希（100000 次迭代）。
  - PowerPoint：写入 `p:modifyVerifier`，SHA-512 强哈希（100000 次迭代）。
- **DOCX 支持**：移除 Word 文档的 `w:documentProtection` / `w:writeProtection` 限制。
- **浏览选择**：支持“选择文件”（多选）和“选择文件夹”，也可以直接把文件或文件夹拖进窗口。文件夹会递归扫描子目录。
- **右键菜单集成**：在“关于与设置”中一键注册/移除资源管理器右键菜单（仅写入当前用户 `HKCU`，无需管理员权限），支持 `.pdf`、`.docx`、`.xlsx`、`.pptx` 文件、文件夹以及文件夹空白处；右键启动后会把路径交给已运行的实例并自动开始处理。
- **处理日志**：界面内实时显示每个文件的结果与错误；同时写入 `%LOCALAPPDATA%\PDFRePWD\logs\pdfrepwd.log`（超过 2 MB 自动轮换为 `pdfrepwd.old.log`），可在界面中直接打开日志目录。
- **无边框窗口**：禁用系统标题栏/边框，使用 CPUI 自绘标题栏，支持：
  - 最小化、最大化/还原、关闭；
  - 拖动标题栏空白处移动窗口、双击切换最大化、右键弹出系统窗口菜单；
  - 点击左上角应用图标弹出窗口菜单；
  - 最大化按钮在 Windows 11 上支持贴靠布局（Snap Layouts）；
  - 窗口仍可通过边缘拖拽缩放，保留系统阴影与 Windows 11 圆角。
- **进度与取消**：处理过程中逐文件显示进度、成功/跳过/失败计数，可中途取消。
- **单实例运行**：重复启动时把路径参数转发给已有实例；已有实例会回到前台并自动开始移除处理。

## 使用方法

1. 运行 `PDFRePWD_v1.0.0.exe`（单文件，无需安装）。
2. 在“限制密码移除”页：把文件/文件夹拖入虚线框，或点击“选择文件 / 选择文件夹”，然后点击“开始处理”。
3. 在“批量加密”页：添加文件/文件夹，输入限制编辑密码，点击“开始加密”。
4. 在“关于与设置”页：开关资源管理器右键菜单、打开日志目录、访问 GitHub 仓库。

### 输出规则

| 操作 | 输出文件名 | 位置 |
| --- | --- | --- |
| 移除限制 | `<原名>_removepwd.<原扩展名>` | 与源文件同目录 |
| 设置限制 | `<原名>_protected.<原扩展名>` | 与源文件同目录 |

- 源文件永远不会被修改；输出采用“同目录临时文件 + 原子替换”的方式写入。
- 移除限制时，如果文档本身没有设置限制（或没有可移除的保护节点），会跳过并在日志中说明，不生成多余副本。
- 文件夹扫描会自动跳过：不支持的文件、Office 临时锁文件（`~$` 开头）、以及已经带有 `_removepwd` / `_protected` 后缀的输出文件。
- 已存在的同名输出会被覆盖。
- 如果文档使用“打开密码”加密（PDF 加密、Office `EncryptionInfo`/`EncryptedPackage`），无法绕过，程序会报告“文件已设置打开密码（加密），无法处理”。

## 修复与改进

- 修复了批处理 PPT / Excel 时可能卡死的问题：不再在源目录创建共享 `tmp` 文件夹，也不再把整个 zip 解压到磁盘；现在完全在内存中读取并重写 OOXML 压缩包，且不再有目录名冲突或残留临时文件。
- 统一输出后缀为 `_removepwd`，修复旧实现中不同格式后缀不一致的问题。
- 修复按“文件名包含 xlsx/pdf/pptx”判断类型导致的误匹配；现在严格按扩展名（不区分大小写）判断，并支持 `.docx`。
- 修复无扩展名或异常文件名导致的崩溃；所有错误都转为可读的中文提示并记录日志，不再静默吞掉。
- 修复一次只能拖入第一个路径的限制；现在支持多文件、多路径拖入与选择。
- 修复处理失败后仍输出“成功”提示、以及按钮/线程状态可能无法恢复的问题；现在逐文件报告真实结果，处理完成后可继续下一次任务。
- 修复关闭主窗口后进程仍驻留、占用单实例锁的问题；现在关闭最后一个窗口即正常退出。
- 不再依赖任何第三方运行时或外部程序，最终产物为单个 `.exe`。

## 技术说明

### 限制密码（Office）

OOXML 文档的编辑限制通过 XML 中的保护节点实现，PDFRePWD 使用内存 ZIP 重写 + 流式 XML 事件过滤来移除或写入这些节点：

- Excel：`xl/worksheets/*.xml` 中的 `sheetProtection`，`xl/workbook.xml` 中的 `workbookProtection`。
- PowerPoint：`ppt/presentation.xml` 中的 `modifyVerifier`（PresentationML 的属性不带命名空间前缀）。
- Word：`word/settings.xml` 中的 `documentProtection`（移除时同时清理 `writeProtection`）。

设置限制密码时的哈希遵循 ISO/IEC 29500 / [MS-OFFCRYPTO] 2.4.2.4 写保护算法：

- 初始哈希 `H0 = Hash(salt || password_utf16le)`；
- 迭代 100000 次 `Hn = Hash(Hn-1 || LE32(n-1))`，使用 SHA-512 与 16 字节随机 salt；
- Excel `sheetProtection` / `workbookProtection` 与 PowerPoint `modifyVerifier` 直接使用 UTF-16LE 密码；
- Word `w:documentProtection` 先把密码规约为旧版 32 位密钥并写成 8 位大写十六进制串（低字节在前），再对该串的 UTF-16LE 编码执行上述算法（ECMA-376 Part 4）。

已使用真实的 Microsoft Word、Excel、PowerPoint 校验：生成的文档会被识别为受限制，并可用设置的密码解除；移除限制后的文档不再受保护。

### PDF

- 移除限制：使用 `lopdf` 以空用户密码解密后再保存为无加密副本。
- 设置限制：使用 `lopdf` 的 AES-256（V5）加密，空用户密码、指定 owner 密码，并设置权限位仅允许打印与复制。

### 界面

- GUI 框架：[CPUI](https://cpui.io/zh-cn/guides/guide/) 0.4.3（CPU 渲染的 Rust 即时模式 UI）。
- 无边框窗口通过 `Options::decorations(false)` 开启；标题栏由 CPUI 容器 `.drag_window()` 实现拖动，最大/最小/关闭分别调用 `ui.set_window_maximized` / `ui.minimize_window` / `ui.request_close`，最大化按钮通过 `.maximize_button()` 启用 Windows 11 贴靠布局。
- 图标取自 `src/icon.ico`：编译期作为 Windows 资源嵌入（任务栏/资源管理器图标），运行时解码为 CPUI 位图用作窗口图标与界面图标。
- 单实例与启动参数转发使用 `cpui-desktop` 的命名管道实现。

## 项目结构

```text
PDFRePWD/
├─ Cargo.toml / Cargo.lock
├─ build.rs                 # 嵌入 icon.ico、版本信息与 DPI/长路径清单
├─ README.md / LICENSE / .gitignore
└─ src/
   ├─ main.rs               # 入口：单实例、命令行路径、无边框窗口选项
   ├─ app.rs                # 应用状态、页面与标题栏绘制、事件轮询
   ├─ worker.rs             # 后台处理线程与进度事件
   ├─ logging.rs            # 本地日志文件（轮换）
   ├─ context_menu.rs       # 资源管理器右键菜单（HKCU 注册表）
   ├─ platform.rs           # 打开资源管理器 / 默认浏览器
   ├─ icon.rs               # icon.ico → CPUI Bitmap
   ├─ icon.ico              # 应用图标
   └─ core/                 # 与界面无关的文档处理引擎
      ├─ mod.rs             # 公共类型与入口
      ├─ atomic.rs          # 同目录临时文件 + 原子替换
      ├─ scan.rs            # 递归扫描与筛选
      ├─ pdf.rs             # PDF 限制移除 / 设置
      └─ ooxml.rs, ooxml/   # DOCX/XLSX/PPTX ZIP + XML 处理、哈希与测试
```

## 构建

环境要求：Windows 10/11 x64、Rust ≥ 1.89（MSVC 工具链）、安装 `icon.ico` 位于 `src/icon.ico`。

```powershell
# 运行测试
cargo test

# 构建发布版
cargo build --release

# 产物：target/release/PDFRePWD.exe（发布版为单文件，已去除控制台窗口并嵌入图标）
# 按发布命名复制：
copy target\release\PDFRePWD.exe PDFRePWD_v1.0.0.exe
```

发布配置已开启 LTO、单代码单元、symbol 剥离与体积优化；运行时不需要额外的 DLL、字体或配置文件。

## 版本历史

### v1.0.0（2026-12-30）

- 使用 Rust + CPUI 完整重写界面与文档处理引擎，产出单文件 `PDFRePWD_v1.0.0.exe`。
- 新增 DOCX 支持、批量设置限制密码、浏览按钮、资源管理器右键菜单、界面与文件日志。
- Windows 无边框窗口与自绘标题栏（最小化/最大化/还原/关闭/系统菜单/贴靠布局）。
- 修复批处理 PPT/Excel 卡死、输出后缀不一致、扩展名误匹配、异常文件名崩溃、关闭后进程驻留等缺陷。

## 许可证

[MIT](LICENSE)
