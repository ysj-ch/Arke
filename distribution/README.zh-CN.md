# Arke Windows 发行工具

本版的文件管理器、终端、安装和设置界面均由 Rust + GPUI 实现。Python 和 PowerShell 只用于构建与验证。安装和日常使用不需要安装这些构建工具。用户说明见 [NATIVE.zh-CN.md](NATIVE.zh-CN.md)。

在已具备 Arke Windows 构建环境的 x64 机器上，从项目根目录运行以下命令。需要 Python 3.11 或更新版本、Rust MSVC 工具链、Visual Studio C++ 生成工具及 Windows SDK。使用仓库锁文件，首次编译需要准备依赖。

```powershell
python distribution/regression.py --repeat 20
python distribution/build.py --network-max manual --network-default manual
python distribution/test_package.py dist/ysj/Arke-0.13.2-ysj.5-x64-manual-setup.exe
./distribution/smoke.ps1 -Installer dist/ysj/Arke-0.13.2-ysj.5-x64-manual-setup.exe
```

编译上限和安装默认值按 offline、intranet、manual 排序，默认值不得超过上限。使用 --reuse 时将校验已编译程序的版本、上限和源码提交。无 Git 的源码归档请直接编译。安装界面只提供上限以内的模式。升级会读取旧配置并按上限收紧。

安装器使用同一份 x64 可执行文件及校验尾部，--verify 仅在全新临时目录写入待安装文件，不创建快捷方式和注册表项。校验和用于识别意外损坏，发行文件没有签名。smoke.ps1 仅供 manual 上限和 manual 默认的版本使用，在独立的便携目录中启动真实应用并抽样检查本地 API、进程和套接字。结果不能替代实机交互、系统集成及网络隔离测试。

ysj.4 的 .NET 实现仅作为历史资料保存在仓库的 legacy-ysj4 目录中，未进入本版构建或源码发行包。如需还原当时的构建环境，请检出 a858c50。
