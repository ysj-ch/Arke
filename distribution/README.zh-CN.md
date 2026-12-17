# Arke YSJ · Windows x64 使用说明

本包基于 Koimsurai/Arke 0.13.2，采用 AGPL-3.0。定制源码见 https://github.com/ysj-ch/Arke/tree/fix/windows-local 。需要 Windows x64 和本机 .NET Framework 4.8。使用当前账户安装，不替换桌面和任务栏，安装程序未签名。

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

## 构建与验证

在仓库根目录执行。构建需要 Python、Rust、MSVC、Windows SDK 和 .NET Framework 编译器。第一次编译可能需要下载依赖。

```powershell
python distribution/build.py --network-default manual --network-max manual
python distribution/build.py --network-max intranet
python distribution/build.py --network-max offline
python distribution/test_guard.py
python distribution/test_setup.py
.\distribution\smoke.ps1 -Installer .\dist\ysj\Arke-0.13.2-ysj.1-x64-manual-setup.exe
```

网络上限从低到高为 offline、intranet、manual。只指定上限时默认模式与上限相同。离线包仍包含部分远程实现，运行时受编译上限约束。产物及 SHA256 位于 dist\ysj。安装器可用 --verify 加一个不存在的临时目录进行解包和策略检查，或使用 --install manual 进行当前用户无界面安装并保留现有关联。安装完成后从开始菜单启动。
## 可选防火墙规则

本包附带 Firewall.ps1，默认只查询。需要额外隔离菜单进程时，在同一用户的管理员 PowerShell 中执行以下命令。安装、模式切换及卸载均不修改这些规则，手动设置后应在卸载前用 Undo 撤销。若指定 App 则同时限制主程序自身的 SFTP 和 WebDAV，可能影响内网，和模式无关。

```powershell
.\Firewall.ps1 -Target Menu -Action Status
.\Firewall.ps1 -Target Menu -Action Block -WhatIf
.\Firewall.ps1 -Target Menu -Action Block
.\Firewall.ps1 -Target Menu -Action Undo
```
