# Arke YSJ · Windows x64 使用说明

本包基于 Koimsurai/Arke 0.13.2，采用 AGPL-3.0。定制源码随本版本的 source.zip 提供，分支为 fix/windows-local。需要 Windows x64 和本机 .NET Framework 4.8。使用当前账户安装，不替换桌面和任务栏，安装程序未签名。

## 安装与设置

运行安装程序。通用包默认选择「手动联网模式」，默认不接管文件夹、不创建桌面快捷方式，保留本地 API，禁用菜单扩展预加载和管理员程序集成。安装器会在当前账户的开始菜单添加 Arke (YSJ)、Arke 网络与隐私、Arke 恢复资源管理器。应用安装在 %LOCALAPPDATA%\Programs\Arke-YSJ。与其他非便携 Arke 实例共用用户配置，安装前请退出其他版本。

安装后可从 Arke 设置 → 集成 → 网络与隐私 → 管理策略重新选择，也可用开始菜单。完成文件操作后点击「保存并重启」。退出请求未完成时不强杀进程。模式从 network.ini 读取，重启生效。包的网络上限编译在应用内，不能通过编辑配置提升，缺少配置或未知模式按离线处理。

- 手动联网允许使用 SFTP、WebDAV、UNC 共享和映射盘。已保存位置、恢复标签和已打开的远程目录可能重新建立连接。本模式不要求每次请求单独确认。
- 内网模式支持可信网段内的 IP 字面量。用逗号分隔 CIDR，可加入 VPN 路由，例如 100.65.0.0/16。请仅添加自己信任的网段。主机名和映射网络盘默认拒绝，请使用直接 IP 地址。HTTPS 证书仍须匹配目标。不会跟随跨越允许范围的 WebDAV 重定向。
- 离线模式阻止 Arke 文件访问路由中的网络位置以及 SFTP、WebDAV 连接。保留本机 API 和本地文件操作。禁用本地 API 后仍保留应用单实例通信。
- 全部模式停用官方更新源、自动网络索引和网络缩略图。原版设置中的相应开关不会覆盖定制策略。右键菜单由 ArkeShell.exe 按需运行，只有手动模式允许预加载。
- 网络策略是应用层限制。系统重解析点、Windows 自身、云同步客户端、外部程序、Shell 扩展或文件对话框可能独立访问网络。需要系统级断网时请使用独立隔离环境或管理员批准的防火墙策略。安装器不自动修改防火墙。日志按钮打开本地 arke.log，其中可有文件路径和拒绝事件，不是逐包审计。
- 诊断可在 PowerShell 运行 & "$env:LOCALAPPDATA\Programs\Arke-YSJ\arke.exe" --network-status 192.168.1.8 。这是本地策略判断，不会访问该地址。

## 文件夹关联和恢复

设置 → 集成可随时开关「用 Arke 打开文件夹」和 Win+E。仅需默认文件夹接管时不要启用管理员程序集成。后者可能触发 UAC。Windows 特殊文件夹、部分任务栏、显式 explorer.exe 和系统直接分发的 Win+E 不一定走启动器。为避免回退循环，此版不捕获现有 Explorer 窗口。

普通文件夹命令使用 %LOCALAPPDATA%\Programs\Arke-YSJ-Recovery\arke.exe。冷启动约 5 秒、已有响应窗口时约 2 秒，判断窗口能否处理消息，不等网络目录列完。本次启动异常会请求 Explorer 打开目录。主程序缺失或 60 秒内失败 3 次，尝试调用恢复副本还原之前的文件夹关联，并在下次启动关闭接管。没有常驻看门狗，启动成功后发生的故障在下一次打开文件夹时检查。恢复日志位于同目录 recovery.log。

需要手动恢复时，使用开始菜单的「Arke 恢复资源管理器」。即使主程序目录损坏，仍可运行 %LOCALAPPDATA%\Programs\Arke-YSJ-Recovery\Recovery.exe --restore。不要手动删除恢复目录。Windows 设置 → 应用 → 已安装的应用 → Arke (YSJ) 可卸载。用户设置、历史备份和恢复工具保留。旧文件位于恢复目录下带时间戳的 backup 子目录，由 destinations.txt 标明顺序。

## 0.13.2-ysj.2 可选工具箱

安装向导中点「选择工具组件…」。全新安装默认开启前八项，外部工具、SSH 与 SFTP 客户端及命令记录默认关闭。选择「全部关闭」可隐藏右键入口。组件开关控制功能启用状态，安装包总是包含独立的 ArkeTools.exe，便于日后启用，无需下载。升级时默认保留文件夹接管和 Win+E。要改回资源管理器，取消保留，并关闭「使用 Arke 打开文件夹」。安装后可在「设置 → 集成 → 网络与隐私 → 管理策略」或开始菜单的「Arke 网络与隐私」修改工具选项，请先关闭工具箱。

在本地文件夹内按 Ctrl+Shift+J，或右键选择「Arke 工具箱」。右键单个文件夹时以该目录为根。选中文件时最多带入 32 项。Ctrl+Shift+H 打开当前目录命令页，可在键盘快捷键设置中修改。工具箱由独立进程按需运行，不注册后台服务，不接收 API 的启动命令。没有 AI 功能。

| 组件 | 操作和限制 |
| --- | --- |
| 搜索 | 手动联网模式下默认查询正在运行的 Everything 客户端的本机索引。客户端不可用时当前目录查询退回普通文件名搜索。全盘查询需运行客户端。可显式打开 Everything 窗口。内容搜索可选 ripgrep，按 PATH 及已安装的 VS Code 路径查找，缺少时回退内置搜索。内置内容搜索按字面匹配 2 MiB 以内的 UTF-8 文本。原有 Arke 搜索框和全盘索引设置保持不变。 |
| 文件工具 | SHA-256、SHA-512、CRC32、MD5、预期摘要校验、字节比较和 Windows Restart Manager 占用查询。仅报告系统能识别的进程。 |
| 工程预览 | BIN 的前 8 KiB、ELF 或 AXF 头、Intel HEX 记录校验与地址范围（上限 16 MiB）、文本及日志前 64 KiB。只读，不执行程序。 |
| 项目 | 向上识别 SCons、CMake、Cargo、Python 等项目。Git 状态、最近 30 次提交、未暂存差异统计、SVN 工作副本状态均按需调用本机命令行工具。只在可信项目中使用。 |
| 磁盘分析 | 目录逻辑大小、最大 250 项、等长非空文件 SHA-256 分组、常见构建目录。硬链接和稀疏文件可能影响空间估算。只列出候选项。 |
| 目录同步 | 从当前目录单向补充到目标，也可选两个目录后检查界面所示方向。只复制预览中的缺失文件。跳过已有文件、链接、.git、.svn、系统和加密项目。已有文件仅比较长度和修改时间。使用临时文件完成单项复制，取消后已复制文件会保留。不会镜像删除、覆盖、复制空目录、ACL 或备用数据流。 |
| 工作区 | 输入组名后添加当前目录或选中的目录。选组后最多打开 8 个本地目录。原生工作区仍管理标签布局。 |
| 目录命令 | 支持模板、插入目录和选中项、复制、独立 PowerShell 和单次非交互式运行。运行前显示实际目录与命令，超时 120 秒。停止只请求终止该次直接启动的程序，子进程可能继续运行。 |
| 外部工具 | 选本机可信 EXE，参数按空格分隔。{dir}、{project}、{file} 和 {files} 分别表示当前目录、项目根、第一项和全部选中项。每项作为独立参数，运行前确认。 |
| SSH 与 SFTP | 使用 Windows OpenSSH 客户端在独立窗口连接主机名或 IPv4，可填写用户名和端口。核对主机指纹，凭据由客户端处理。内置远程位置继续遵循原有 Arke 网络策略。 |

仅手动联网模式开放工具箱中的外部程序、Everything、ripgrep、命令执行、Git、SVN、SSH 和 SFTP。第三方程序、插件及命令可能自行访问网络。内网及离线模式保留内置文件搜索、预览、分析等本机操作。扫描不跟随重解析点、映射网络盘和脱机占位符。单次内置扫描最多检查 100000 项，结果列表最多显示 1500 项，普通搜索和索引查询最多取 1000 项。包含不可访问项目时结果可能不完整。

### 当前目录的命令历史

在「选择工具组件」中启用「目录命令」，再勾选「在本机加密保存地址栏和工具箱的已运行命令」。记录地址栏成功启动的命令及工具箱内完成的单次命令。地址栏只知道启动结果，工具箱另有退出码。独立终端、第三方应用和远程终端的输入不记录。工具箱可选「本次不记录」。过滤常见敏感参数时仍可能遗漏，避免把密码和令牌写在命令行。

按 Ctrl+Shift+H 后，可按目录、项目、全部、已固定切换范围。按上下键或双击只填入命令。再次运行使用顶部显示的当前目录和 PowerShell，请检查原始命令语法。历史按目录和来源合并重复命令，保留最近 500 条未固定项。支持逐条移除和按筛选范围清空。关闭记录不会删除旧历史。

命令、外部工具配置和目录组保存在 %LOCALAPPDATA%\Arke-YSJ\Tools\records.bin，使用当前 Windows 用户的 DPAPI 加密。便携测试时改用 data\tools。卸载保留这些数据。同一用户下的程序可访问这些记录，命令行或其他应用自己的日志也可能留下内容。

## 构建与验证

在仓库根目录执行。构建需要 Python、Rust、MSVC、Windows SDK 和 .NET Framework 编译器。第一次编译可能需要下载依赖。

```powershell
python distribution/build.py --network-default manual --network-max manual
python distribution/build.py --network-max intranet
python distribution/build.py --network-max offline
python distribution/test_guard.py
python distribution/test_setup.py
python distribution/test_tools.py
.\distribution\smoke.ps1 -Installer .\dist\ysj\Arke-0.13.2-ysj.2-x64-manual-setup.exe
```

设置 ARKE_TEST_EVERYTHING=1 后运行 test_tools.py 可额外验证本机正在运行的 Everything 客户端。工具测试需可用的 Git 和 Windows PowerShell。

网络上限从低到高为 offline、intranet、manual。只指定上限时默认模式与上限相同。离线包仍包含部分远程实现，运行时受编译上限约束。产物及 SHA256 位于 dist\ysj。安装器可用 --verify 加一个不存在的临时目录进行解包和策略检查，或使用 --install manual 进行当前用户无界面安装并保留现有关联。安装完成后从开始菜单启动。
## 可选防火墙规则

本包附带 Firewall.ps1，默认只查询。需要额外隔离菜单进程时，在同一用户的管理员 PowerShell 中执行以下命令。安装、模式切换及卸载均不修改这些规则，手动设置后应在卸载前用 Undo 撤销。若指定 App 则同时限制主程序自身的 SFTP 和 WebDAV，可能影响内网，和模式无关。

```powershell
.\Firewall.ps1 -Target Menu -Action Status
.\Firewall.ps1 -Target Menu -Action Block -WhatIf
.\Firewall.ps1 -Target Menu -Action Block
.\Firewall.ps1 -Target Menu -Action Undo
```
