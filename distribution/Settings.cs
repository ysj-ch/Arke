using System;
using System.Drawing;
using System.IO;
using System.Linq;
using System.Diagnostics;
using System.Windows.Forms;
using Microsoft.Win32;
using System.Collections.Generic;
using System.Reflection;
using System.Text;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Threading;

internal static partial class ArkeDistribution {
    const string UninstallKey=@"Software\Microsoft\Windows\CurrentVersion\Uninstall\Arke-YSJ";
    static string Menu(string name){return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs),name+".lnk");}
    static string SettingsExe=Path.Combine(App,"ArkeSettings.exe");
    static string Tools=Path.Combine(Rescue,"Recovery.exe");
    static string DirectoryName(string path){return Path.GetDirectoryName(path);}
    static string DesktopLink=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),"Arke (YSJ).lnk");
    static string Entry=Menu("Arke (YSJ)");
    static string Preferences=Menu("Arke 网络与隐私");
    static string RestoreLink=Menu("Arke 恢复资源管理器");
    static string Read(string key,string fallback){
        if(File.Exists(Config))foreach(var s in File.ReadAllLines(Config))if(s.StartsWith(key+"=",StringComparison.Ordinal)) return s.Substring(key.Length+1);
        return fallback;
    }
    static string Hash(string path){
        using(var sha=SHA256.Create())using(var stream=File.OpenRead(path))return BitConverter.ToString(sha.ComputeHash(stream)).Replace("-","");
    }
    static void Shortcut(string file,string target,string args){
        dynamic ws=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        dynamic sc=ws.CreateShortcut(file);
        sc.TargetPath=target;sc.Arguments=args;sc.WorkingDirectory=DirectoryName(target);
        sc.IconLocation=(target==Tools?Backup:Exe)+",0";sc.Save();
    }
    static string Options(int mode,string trusted,bool api,bool warm,bool admin){
        if(mode<0 || mode>Build.Max)throw new ArgumentException("此安装包不允许该模式");
        if(trusted.Length>1024 || trusted.Contains("\r")||trusted.Contains("\n")||!trusted.Split(',').All(ValidNetwork))throw new ArgumentException("请输入以逗号分隔的 CIDR 网段，如 192.168.1.0/24");
        return "mode="+Modes[mode]+"\ntrusted="+trusted+"\napi="+(api?"1":"0")+"\nwarm="+(warm&&mode==2?"1":"0")+"\nadmin="+(admin?"1":"0")+"\n";
    }
    static void CheckPanel(string folder){
        for(int i=0;i<PanelFiles.Names.Length;i++)
            Require(Hash(Path.Combine(folder,PanelFiles.Names[i]))==PanelFiles.Hashes[i],"面板文件校验失败 "+PanelFiles.Names[i]);
    }
    static void Extract(string dest) {
        Directory.CreateDirectory(dest);
        using(var stream=Assembly.GetExecutingAssembly().GetManifestResourceStream("payload"))
        using(var zip=new ZipArchive(stream,ZipArchiveMode.Read)){
            var files=new List<string>{"arke.exe","ArkeSettings.exe","ArkeTools.exe","LICENSE","NOTICE","README.zh-CN.md","Firewall.ps1","Serial.pkg"};
            files.AddRange(PanelFiles.Names);
            if(Parts.RemoteHash.Length>0)files.Add("Remote.pkg");
            foreach(string name in files){
                zip.GetEntry(name).ExtractToFile(Path.Combine(dest,name));
            }
        }
        CheckPanel(dest);
        Require(Hash(Path.Combine(dest,"Serial.pkg"))==Parts.SerialHash,"串口组件校验失败");
        if(Parts.RemoteHash.Length>0)Require(Hash(Path.Combine(dest,"Remote.pkg"))==Parts.RemoteHash,"远程组件校验失败");
        if(Hash(Path.Combine(dest,"ArkeTools.exe"))!=ToolsBuild.Sha)throw new InvalidDataException("工具箱校验失败");
        if(Hash(Path.Combine(dest,"arke.exe"))!=Build.Sha)throw new InvalidDataException("应用校验失败");
        File.Copy(Path.Combine(dest,"arke.exe"),Path.Combine(dest,"ArkeShell.exe"));
    }
    static void CheckToolsClosed() {
        foreach(var process in new[]{"ArkeTools","ArkeRemote","ArkeSerial","ArkePanel"})
        foreach(var p in Process.GetProcessesByName(process))using(p) {
            string name=null;
            try{name=p.MainModule.FileName;}catch{}
            if(name!=null && name.StartsWith(App+"\\",StringComparison.OrdinalIgnoreCase))
                throw new IOException("请先退出带有终端面板的 Arke 窗口，并关闭独立工具箱、远程工作台与串口终端。");
        }
    }
    // Only replace files named in this build's manifest. No recursive cleanup of a user directory.
    static void Components(string data,Action<string,string> put) {
        var lines=data.Split('\n');
        var enabled=Catalog.Enabled((lines.FirstOrDefault(x=>x.StartsWith("tools=",StringComparison.Ordinal))??"tools=").Substring(6));
        foreach(var id in new[]{"Serial","Remote"}){
            bool remote=id=="Remote";
            bool active=enabled.Contains(id.ToLowerInvariant()) && (!remote || (Catalog.CanRemote && lines.Contains("mode=manual")));
            var folder=Path.Combine(App,id);
            var names=remote?Parts.RemoteFiles:Parts.SerialFiles;
            if(Directory.Exists(folder) && (File.GetAttributes(folder)&FileAttributes.ReparsePoint)!=0)
                throw new IOException("组件目录不能是链接。");
            if(!active){
                foreach(string file in names){
                    var path=Path.Combine(folder,file);
                    if(File.Exists(path))put(null,path);
                }
                continue;
            }
            var source=Path.Combine(App,id+".pkg");
            if(Hash(source)!=(remote?Parts.RemoteHash:Parts.SerialHash))throw new InvalidDataException("可选组件文件校验失败，请重新安装。");
            Directory.CreateDirectory(folder);
            using(var archive=ZipFile.OpenRead(source)){
                foreach(var name in names){
                    var target=Path.Combine(folder,name);
                    var temp=Path.Combine(folder,Guid.NewGuid().ToString("N")+".stage");
                    try{archive.GetEntry(name).ExtractToFile(temp);put(temp,target);}
                    finally{if(File.Exists(temp))File.Delete(temp);}
                }
            }
        }
    }
    static void Configure(string data){
        CheckToolsClosed();StopGracefully();
        var actions=new List<Action>();
        var backups=new List<string>();
        try{
            Components(data,(src,to)=>{
                var partial=to+"."+Guid.NewGuid().ToString("N")+".old";
                if(File.Exists(to)){
                    if((File.GetAttributes(to)&FileAttributes.ReparsePoint)!=0)throw new IOException("组件文件不能是链接。");
                    File.Move(to,partial);backups.Add(partial);
                }
                actions.Add(()=>{if(File.Exists(to))File.Delete(to);if(File.Exists(partial))File.Move(partial,to);});
                if(src!=null)File.Copy(src,to);
            });
            Atomic(Config,data);
        }catch{
            actions.Reverse();
            foreach(var undo in actions)try{undo();}catch(Exception e){Log(e.Message);}
            throw;
        }
        foreach(var file in backups)try{File.Delete(file);}catch(Exception ex){Log(ex.Message);}
    }
    static void Install(string policy,string integration,bool desktop) {
        CheckToolsClosed();
        Directory.CreateDirectory(Programs);
        foreach(var dir in new[]{App,Rescue})if(Directory.Exists(dir) && (File.GetAttributes(dir)&FileAttributes.ReparsePoint)!=0)throw new IOException("拒绝写入重解析目录 "+dir);
        if(File.Exists(Exe) && !File.Exists(Config) && Hash(Exe)!="66588630E2F48A462A73323131F0236DE547F3CAA1BD50D410638692F4FC82FB")throw new IOException("存在无法确认的旧安装，请先检查 "+App);
        string stage=Path.Combine(Programs,"Arke-YSJ-stage-"+Guid.NewGuid().ToString("N"));
        try {
            Extract(stage);
            Atomic(Path.Combine(stage,"network.ini"),policy);
            if(integration!="keep")Atomic(Path.Combine(stage,"integration.once"),integration);
            if(!WaitFor(Path.Combine(stage,"arke.exe"),"--version",15000))throw new IOException("新版本无法启动，原安装未修改。");
            StopGracefully();
            Directory.CreateDirectory(Rescue);
            string rollback=Path.Combine(Rescue,"backup-"+DateTime.UtcNow.ToString("yyyyMMdd-HHmmss-fff"));
            Directory.CreateDirectory(rollback);
            var changed=new List<string>();
            Action<string,string> replace=(src,to)=>{
                string old=Path.Combine(rollback,changed.Count.ToString());
                if(File.Exists(to) && (File.GetAttributes(to)&FileAttributes.ReparsePoint)!=0)throw new IOException("目标文件不能是链接。");
                if(File.Exists(to)) File.Copy(to,old);
                changed.Add(to);
                if(src==null)File.Delete(to);else File.Copy(src,to,true);
            };
            try{
                Directory.CreateDirectory(App);
                foreach(string file in Directory.GetFiles(stage))replace(file,Path.Combine(App,Path.GetFileName(file)));
                string oldRemote=Path.Combine(App,"Remote.pkg");
                if(!Catalog.CanRemote && File.Exists(oldRemote))replace(null,oldRemote);
                CheckPanel(App);
                Components(policy,replace);
                replace(SettingsExe,Guard);replace(SettingsExe,Tools);replace(Exe,Backup);
                if(Hash(Path.Combine(App,"ArkeTools.exe"))!=ToolsBuild.Sha || Hash(Exe)!=Build.Sha || Hash(Backup)!=Build.Sha || Hash(Path.Combine(App,"ArkeShell.exe"))!=Build.Sha)throw new IOException("安装校验失败");
                foreach(string lnk in new[]{Entry,Preferences,RestoreLink,desktop?DesktopLink:null}){
                    if(lnk==null)continue;
                    if(File.Exists(lnk))File.Copy(lnk,Path.Combine(rollback,changed.Count.ToString()));
                    changed.Add(lnk);
                }
                Shortcut(Entry,Exe,"");Shortcut(Preferences,SettingsExe,"");
                Shortcut(RestoreLink,Tools,"--restore");
                if(desktop) Shortcut(DesktopLink,Exe,"");
                File.WriteAllLines(Path.Combine(rollback,"destinations.txt"),changed);
                using(var key=Registry.CurrentUser.CreateSubKey(UninstallKey)){
                    key.SetValue("DisplayName","Arke (YSJ)");
                    key.SetValue("DisplayVersion",Build.Version);
                    key.SetValue("DisplayIcon",Exe);
                    key.SetValue("InstallLocation",App);
                    key.SetValue("UninstallString",Quote(Tools)+" --uninstall");
                }
            }catch{
                for(int i=changed.Count-1;i>=0;i--){
                    var old=Path.Combine(rollback,i.ToString());
                    try{if(File.Exists(old))File.Copy(old,changed[i],true);else if(File.Exists(changed[i]))File.Delete(changed[i]);}catch(Exception ex){Log("Rollback: "+ex.Message);}
                }
                throw;
            }
        }finally{
            if(Directory.Exists(stage)){
                foreach(string f in Directory.GetFiles(stage))File.Delete(f);
                Directory.Delete(stage);
            }
        }
    }
    static void Remove(){
        if(MessageBox.Show("恢复文件夹关联并卸载 Arke (YSJ)？个人设置和备份将保留。","Arke",MessageBoxButtons.YesNo)!=DialogResult.Yes)return;
        CheckToolsClosed();StopGracefully();
        if(!Restore())throw new IOException("恢复未完成，保留安装。");
        dynamic ws=Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell"));
        foreach(string link in new[]{Entry,Preferences,RestoreLink,DesktopLink}){
            if(File.Exists(link) && new[]{Exe,SettingsExe,Tools}.Contains((string)ws.CreateShortcut(link).TargetPath,StringComparer.OrdinalIgnoreCase))File.Delete(link);
        }
        Components("",(src,to)=>File.Delete(to));
        foreach(string f in PanelFiles.Names){
            string target=Path.Combine(App,f);
            if(File.Exists(target) && Hash(target)==PanelFiles.Hashes[Array.IndexOf(PanelFiles.Names,f)])File.Delete(target);
        }
        foreach(string f in new[]{Path.Combine(App,"Serial.pkg"),Path.Combine(App,"Remote.pkg"),Guard,Backup,Exe,SettingsExe,Config,Path.Combine(App,"ArkeTools.exe"),Path.Combine(App,"ArkeShell.exe"),Path.Combine(App,"integration.once"),Path.Combine(App,"LICENSE"),Path.Combine(App,"NOTICE"),Path.Combine(App,"README.zh-CN.md"),Path.Combine(App,"Firewall.ps1")}){
            if(File.Exists(f))File.Delete(f);
        }
        Registry.CurrentUser.DeleteSubKey(UninstallKey,false);
        MessageBox.Show("已卸载。恢复工具、历史备份和用户配置已保留。");
    }
    static Label TextAt(Control form,string text,int y,int height,int size,bool bold) {
        var l=new Label{Text=text,Left=26,Top=y,Width=520,Height=height,Font=new Font("Microsoft YaHei UI",size,bold?FontStyle.Bold:FontStyle.Regular),ForeColor=Color.FromArgb(27,46,70)};
        form.Controls.Add(l);return l;
    }
    static CheckBox Check(Control f,string label,int y,bool value){
        var c=new CheckBox{Text=label,Left=30,Top=y,Width=515,Height=28,Checked=value};
        f.Controls.Add(c);return c;
    }
    static int Show(bool setup){
        using(var f=new Form{Text=setup?"安装 Arke (YSJ)":"Arke · 网络与隐私",ClientSize=new Size(576,setup?645:552),StartPosition=FormStartPosition.CenterScreen,Font=new Font("Microsoft YaHei UI",10),BackColor=Color.White,FormBorderStyle=FormBorderStyle.FixedDialog,MaximizeBox=false,MinimizeBox=false,AutoScaleMode=AutoScaleMode.Dpi}){
            TextAt(f,setup?"安装 Arke":"网络与隐私",20,42,19,true);
            TextAt(f,"版本 "+Build.Version+"    ·    安装包网络上限为"+Labels[Build.Max],68,28,10,false);
            var modes=new ComboBox{Left=30,Top=103,Width=510,DropDownStyle=ComboBoxStyle.DropDownList};
            f.Controls.Add(modes);
            modes.Items.AddRange(Labels.Take(Build.Max+1).ToArray());
            int index=Array.IndexOf(Modes,Read("mode",Modes[Build.Default]));
            modes.SelectedIndex=Math.Min(Build.Max,Math.Max(0,index));
            var note=TextAt(f,"",144,50,10,false);
            TextAt(f,"可信网段（CIDR，以英文逗号分隔）",200,25,10,true);
            var ranges=new TextBox{Text=Read("trusted",Defaults),Left=30,Top=231,Width=510};
            f.Controls.Add(ranges);
            var api=Check(f,"允许本机脚本通过 API 查询和操作 Arke",273,Read("api","1")=="1");
            var warm=Check(f,"启动时预加载第三方右键菜单扩展",304,Read("warm","0")=="1");
            var admin=Check(f,"允许接管管理员程序的文件夹跳转（另需系统授权）",335,Read("admin","0")=="1");
            Action refresh=delegate{
                ranges.Enabled=modes.SelectedIndex==1;
                warm.Enabled=modes.SelectedIndex==2;
                note.Text=new[]{"仅处理本地路径。此策略不能隔离系统组件和第三方扩展。","仅允许可信网段内的 IP 地址。请直接输入 IP，映射盘请改用 UNC 路径。","可主动访问 SFTP、WebDAV 和共享目录。关闭自动更新和网络自动索引。"}[modes.SelectedIndex];
            };
            modes.SelectedIndexChanged+=(s,e)=>refresh();refresh();
            var folders=Check(f,"使用 Arke 打开文件夹，启动故障时回退到 Windows",368,false);
            var keys=Check(f,"同时使用 Arke 打开 Win + E",399,false);
            var desktop=Check(f,"创建桌面快捷方式",430,false);
            folders.Visible=keys.Visible=desktop.Visible=setup;
            bool upgrading=setup && File.Exists(Exe) && File.Exists(Config);
            var keep=Check(f,"保留当前的文件夹和 Win + E 打开方式",364,upgrading);
            keep.Visible=upgrading;
            if(upgrading){folders.Top=394;keys.Top=422;desktop.Top=450;}
            Action enableIntegration=delegate{
                folders.Enabled=!keep.Checked;
                keys.Enabled=folders.Enabled && folders.Checked;
                if(!keys.Enabled)keys.Checked=false;
            };
            keep.CheckedChanged+=(s,e)=>enableIntegration();
            folders.CheckedChanged+=(s,e)=>enableIntegration();
            enableIntegration();
            string features=Read("tools",Catalog.Defaults);
            bool history=Read("history","0")=="1" && Catalog.Enabled(features).Contains("commands");
            int top=setup?(upgrading?486:466):375;
            var choose=new Button{Left=28,Top=top,Width=146,Height=36,Text="选择工具组件…"};
            var chosen=TextAt(f,Catalog.Summary(features,history),top+6,30,10,false);
            chosen.Left=185;chosen.Width=360;f.Controls.Add(choose);
            choose.Click+=(s,e)=>{Catalog.Choose(f,ref features,ref history,modes.SelectedIndex);chosen.Text=Catalog.Summary(features,history);};
            TextAt(f,setup?"Alt + F12 打开终端面板。SSH 和串口可在「选择工具组件」中勾选。":"保存后重启 Arke 生效。请先完成文件传输。",top+46,36,10,false);
            var save=new Button{Text=setup?"安装并启动":"保存并重启",Left=382,Top=f.ClientSize.Height-67,Width=157,Height=43,BackColor=Color.FromArgb(22,84,165),ForeColor=Color.White,FlatStyle=FlatStyle.Flat};
            var cancel=new Button{Text="取消",Left=251,Top=save.Top,Width=115,Height=43,DialogResult=DialogResult.Cancel};
            f.Controls.Add(save);f.Controls.Add(cancel);f.CancelButton=cancel;
            if(!setup){
                var logs=new Button{Text="查看本地日志",Left=27,Top=save.Top,Width=146,Height=43};
                logs.Click+=(s,e)=>{string log=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),@"Arke\arke.log");if(File.Exists(log))Run(Path.Combine(Environment.SystemDirectory,"notepad.exe"),Quote(log));};
                f.Controls.Add(logs);
            }
            save.Click+=(s,e)=>{
                try{
                    save.Enabled=false;f.UseWaitCursor=true;f.Refresh();
                    string data=Options(modes.SelectedIndex,ranges.Text,api.Checked,warm.Checked,admin.Checked)+Catalog.Options(features,history);
                    if(setup) Install(data,keep.Checked?"keep":folders.Checked?(keys.Checked?"win-e":"folders"):"off",desktop.Checked);
                    else Configure(data);
                    Run(Exe,"");f.Close();
                }catch(Exception ex){MessageBox.Show(ex.Message,"Arke");}
                finally{save.Enabled=true;f.UseWaitCursor=false;}
            };
            f.ShowDialog();
        }
        return 0;
    }

    static void Require(bool condition,string what){if(!condition)throw new Exception(what);}
    static void Verify(string dest) {
        long now=DateTime.UtcNow.Ticks;
        Require(!Threshold(now,new[]{now,now}),"early restore");
        Require(Threshold(now,new[]{now,now-1,now-2}),"repeated failures");
        Require(!Threshold(now,new[]{now,now,now-TimeSpan.TicksPerMinute-1}),"expired failures");
        Require(!ValidNetwork("example.com/24") && !ValidNetwork("0.0.0.0/0") && Defaults.Split(',').All(ValidNetwork),"CIDR");
        Require(Quote(@"C:\")== "\"C:\\\\\"","drive root quoting");
        if(Directory.Exists(dest))throw new IOException("验证目录必须不存在");
        Extract(dest);
        var exe=Path.Combine(dest,"arke.exe");
        Require(Hash(exe)==Hash(Path.Combine(dest,"ArkeShell.exe")),"shell image");
        var cfg=Path.Combine(dest,"network.ini");
        for(int m=0;m<=Build.Max;m++){
            Atomic(cfg,Options(m,Defaults,true,false,false));
            foreach(string host in new[]{"192.168.1.8","8.8.8.8","example.org"}){
                var info=new ProcessStartInfo(exe,"--network-status "+host){UseShellExecute=false,RedirectStandardOutput=true,CreateNoWindow=true};
                using(var p=Process.Start(info)){
                    Require(p.WaitForExit(12000),"policy timeout");
                    var actual=p.StandardOutput.ReadToEnd();
                    bool expected=m==2 || (m==1 && host=="192.168.1.8");
                    Require(actual.Contains("allowed=Some("+(expected?"true":"false")+")") && actual.Contains("max="+Modes[Build.Max]) && actual.Contains("warm=false"),"policy "+actual);
                }
            }
        }
        Require(Catalog.Options("search",true).Contains("history=0"),"history without commands");
        Require(Catalog.Options("commands",true).Contains("history=1"),"history opt-in");
        Atomic(cfg,Options(Build.Default,Defaults,true,false,false)+Catalog.Options(Catalog.Defaults,false));
        Require(!File.Exists(Path.Combine(dest,"Remote","ArkeRemote.exe")) && !File.Exists(Path.Combine(dest,"Serial","ArkeSerial.exe")),"组件应按需安装");
        File.WriteAllText(Path.Combine(dest,"verified.txt"),"Policy, extraction, checksum, command quoting and recovery thresholds passed.");
    }
    [STAThread]
    static int Main(string[] args) {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        bool silent=args.Length>0 && (args[0]=="--verify" || args[0]=="--install");
        try{
#if SETUP
            if(args.Length==2 && args[0]=="--verify"){Verify(Path.GetFullPath(args[1]));return 0;}
            if(args.Length>0 && args[0]=="--install"){
                int choice=args.Length>1?Array.IndexOf(Modes,args[1]):Build.Default;
                Install(Options(choice,Defaults,true,false,false)+Catalog.Options(Read("tools",Catalog.Defaults),Read("history","0")=="1"),"keep",false);return 0;
            }
            return Show(true);
#else
            if(Path.GetFileName(Self).Equals("arke.exe",StringComparison.OrdinalIgnoreCase))return Handle(args);
            if(args.Length==1 && args[0]=="--uninstall"){Remove();return 0;}
            if(args.Length==1 && args[0]=="--restore"){
                if(MessageBox.Show("正常退出 Arke 并恢复之前的文件夹打开方式？","Arke",MessageBoxButtons.YesNo)==DialogResult.Yes){
                    StopGracefully();
                    if(Directory.Exists(App))Atomic(Path.Combine(App,"integration.once"),"off");
                    if(!Restore())throw new IOException("未能恢复，请查看本地日志。");
                    MessageBox.Show("已恢复文件夹关联。");
                }
                return 0;
            }
            return Show(false);
#endif
        }catch(Exception e){
            Log(e.ToString());
            if(!silent)MessageBox.Show(e.Message,"Arke",MessageBoxButtons.OK,MessageBoxIcon.Error);
            else Console.Error.WriteLine(e);
            return 1;
        }
    }
}
