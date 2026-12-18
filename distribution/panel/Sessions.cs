using System;
using System.IO;
using System.Drawing;
using System.Reflection;
using System.Diagnostics;
using System.Linq;
using System.Windows.Forms;
using System.Runtime.InteropServices;
using System.Collections.Generic;

internal sealed partial class PanelHost {
    string lastLocal;
    readonly Dictionary<TabPage,Link> shells=new Dictionary<TabPage,Link>();
    readonly HashSet<TabPage> remotePages=new HashSet<TabPage>();
    readonly Dictionary<TabPage,string> scopes=new Dictionary<TabPage,string>();
    Type remoteType;
    string CurrentLocal(){
        if(current==null)return Tools.Folder(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile));
        return current.Dir();
    }
    string LocalSide(){
        try{return CurrentLocal();}catch{
            return Tools.Folder(lastLocal??Environment.GetFolderPath(Environment.SpecialFolder.UserProfile));
        }
    }
    void OpenSettings()=>Tools.Launch(Path.Combine(Tools.Base,"ArkeSettings.exe"),"",Tools.Base);
    internal void Open(Packet msg){
        var loc=msg.location;
        var kind=msg.action;
        if(loc?.kind=="local"&&!loc.Wsl){
            try{lastLocal=loc.Dir();}catch{}
        }
        if(kind=="remote"){Remote(loc?.kind=="sftp"?loc:null);return;}
        if(kind=="serial"){Serial();return;}
        if(loc?.kind=="unsupported")throw new InvalidOperationException("此位置不提供 SSH 终端。请切换至本地目录或 SFTP，或从「新建」连接。");
        if(loc?.kind=="sftp"){
            PanelPolicy.Demand("remote",true);
            foreach(var page in remotePages){
                if((bool)RemoteCall(page,"Matches",loc.host,loc.port,loc.user??"")){
                    tabs.SelectedTab=page;
                    RemoteCall(page,"Select",kind,loc.path,settings.follow);
                    return;
                }
            }
            Remote(loc);return;
        }
        if(kind=="toggle"||kind=="terminal"){
            if(kind=="toggle" && tabs.TabCount>0){FocusSession();return;}
            if(loc?.Wsl==true){NewShell("wsl",loc.path);return;}
            if(!PanelPolicy.Enabled("commands",true)){
                if(PanelPolicy.Enabled("serial") && !PanelPolicy.Enabled("commands"))Serial();
                else if(PanelPolicy.Enabled("remote",true))Remote(null);
                else Status("本地终端需要「目录命令」和手动联网模式。其他组件可从「工具」选择。");
                return;
            }
            string target=CurrentLocal();
            var existing=shells.FirstOrDefault(x=>x.Value.Live && Tools.Paths.Equals(x.Value.Folder,target));
            if(existing.Key!=null){tabs.SelectedTab=existing.Key;FocusSession();return;}
            if(tabs.SelectedTab!=null && shells.TryGetValue(tabs.SelectedTab,out var link) && settings.follow!=0 && link.Follow(target)){
                FocusSession();return;
            }
            NewShell("powershell",target);return;
        }
        if(kind=="tools")kind=Catalog.Keys.Take(9).FirstOrDefault(Tools.IsEnabled)??"";
        if(kind.Length==0){Status("在「新建」中选择已启用的终端类型。");return;}
        OpenTool(kind,msg);
    }
    void Room(){Tools.Check(tabs.TabCount<12,"最多打开 12 个面板标签，请先关闭不用的会话。");}
    void Attach(TabPage page,string scope){
        scopes[page]=scope;
        tabs.TabPages.Add(page);tabs.Visible=true;blank.Visible=false;tabs.SelectedTab=page;
        UpdateStatus();StyleSessions();
    }
    internal void NewShell(string kind,string folder){
        Room();PanelPolicy.Demand("commands",true);
        var link=new Link();
        var label=kind=="cmd"?"CMD":kind=="powershell"?"PowerShell":"WSL";
        var page=new TabPage("  "+label+"  ·  "+Path.GetFileName(folder.TrimEnd('\\'))+"  ");
        var term=new Terminal(link){Dock=DockStyle.Fill};
        term.Failure+=Status;
        term.Shortcut+=Shortcut;
        term.BecameReady+=()=>{term.Theme(dark,settings.font);term.EscapeToHost(settings.escape);};
        term.DirectoryHint+=path=>{
            if(ending||page.IsDisposed)return;
            page.Text="  "+label+"  ·  "+Path.GetFileName(path.TrimEnd('\\'))+"  ";
            if(page==tabs.SelectedTab){
                UpdateStatus();
                if(settings.follow==2 && Visible && current?.kind=="local" && !current.Wsl &&
                    !Tools.Paths.Equals(current.path,path) && !obscured)send("local "+path);
            }
        };
        try{
            link.Start(kind,folder);
            shells[page]=link;page.Controls.Add(term);Attach(page,folder);_=term.Start();
        }catch{link.Dispose();term.Dispose();page.Dispose();throw;}
    }
    void Shortcut(string code){
        if(code=="fold")Collapse();
        else if(code=="escape"&&settings.escape)SetForegroundWindow(main.Handle);
    }
    void FollowFolder(){
        if(current==null||settings.follow==0||tabs.SelectedTab==null||!Visible||obscured)return;
        if(current.kind=="local" && !current.Wsl && shells.TryGetValue(tabs.SelectedTab,out var session)){
            if(!session.Live||Tools.Paths.Equals(current.path,session.Folder))return;
            if(!session.Follow(current.path))Status("保留原会话  ·  "+session.Folder+"    当前终端忙或不支持自动跟随，点地址栏终端可在新目录打开。");
        }else if(current.kind=="sftp" && remotePages.Contains(tabs.SelectedTab)){
            var page=tabs.SelectedTab;
            if((bool)RemoteCall(page,"Matches",current.host,current.port,current.user??""))
                RemoteCall(page,"Follow",current.path);
        }
    }
    void RevealFolder(){
        if(tabs.SelectedTab==null)return;
        if(shells.TryGetValue(tabs.SelectedTab,out var link)){
            Tools.Check(link.Kind=="powershell","此终端不提供当前目录通知。");
            send("local "+Tools.Folder(link.Folder));
        }else RemoteCall(tabs.SelectedTab,"Reveal");
    }
    void FocusSession(){
        if(tabs.SelectedTab==null || !Visible)return;
        var term=tabs.SelectedTab.Controls.OfType<Terminal>().FirstOrDefault();
        if(term!=null)term.ActivateTerminal();else RemoteCall(tabs.SelectedTab,"Focus");
    }
    void UpdateStatus(){
        var page=tabs.SelectedTab;
        if(page==null){Status("选择一个面板开始使用");return;}
        if(shells.TryGetValue(page,out var shell)){
            Status((shell.Kind=="wsl"?"WSL":"本机")+"    "+shell.Folder+"    ·    "+(shell.Reason??"Ctrl + Shift + C 复制    Ctrl + Shift + V 粘贴"));
        }else if(scopes.TryGetValue(page,out var value))Status(value);
    }
    void CheckSessions(){
        var page=tabs.SelectedTab;
        if(page==null || !Visible)return;
        if(shells.TryGetValue(page,out var link)&&!link.Live && !page.Text.EndsWith("已结束")){
            page.Text+=" 已结束";UpdateStatus();
        }
        if(page.Tag is TextBox report)Sample(report);
    }
    internal void OpenTool(string key,Packet packet){
        Room();PanelPolicy.Demand(key,key=="external");
        var dir=CurrentLocal();
        var items=(packet.selected??Array.Empty<string>()).Take(32).Select(Tools.Local).ToArray();
        if(key=="sync" && packet.peer?.kind=="local" && !packet.peer.Wsl && items.Length==0)
            items=new[]{dir,packet.peer.Dir()};
        int ix=Array.IndexOf(Catalog.Keys,key);Tools.Check(ix>=0&&ix<=8,"未知工具。");
        var form=new Tools(dir,items,key=="commands");form.Embed(key,packet.query);
        var page=new TabPage("  "+Catalog.Labels[ix].Split('·')[0].Trim()+"  ");
        page.Controls.Add(form);Attach(page,"本机    "+dir);form.Show();
    }
    internal void Serial(){
        PanelPolicy.Demand("serial",false);Room();
        var asm=Assembly.LoadFrom(Tools.Local(Path.Combine(Tools.Base,"Serial","ArkeSerial.exe")));
        var form=(Form)asm.GetType("SerialExport",true).GetMethod("Open").Invoke(null,null);
        var page=new TabPage("  串口  ");page.Controls.Add(form);
        Attach(page,"串口    仅手动打开设备");form.Show();
        form.FormClosed+=(s,e)=>{if(!ending && !page.IsDisposed)BeginInvoke((Action)(()=>Drop(page,true)));};
    }
    object RemoteCall(TabPage page,string action,params object[] data){
        if(page==null||!remotePages.Contains(page))return null;
        return remoteType.GetMethod("Dispatch").Invoke(null,new object[]{page,action,data});
    }
    internal void Remote(Place loc){
        Room();PanelPolicy.Demand("remote",true);
        Tools.Check(remotePages.Count<8,"最多同时连接 8 个服务器。");
        if(remoteType==null){
            var asm=Assembly.LoadFrom(Tools.Local(Path.Combine(Tools.Base,"Remote","ArkeRemote.exe")));
            remoteType=asm.GetType("DockExport",true);
        }
        var tab=(TabPage)remoteType.GetMethod("LoginPage").Invoke(null,new object[]{
            this,LocalSide(),loc?.host,loc?.port??22,loc?.user??"",loc?.path??"",new Action<string>(message=>{
                if(message.StartsWith("server ",StringComparison.Ordinal)){if(Visible && !obscured)send(message);}
                else Shortcut(message);
            })});
        if(tab==null)return;
        remotePages.Add(tab);Attach(tab,"远程 SSH    ·    "+tab.Text);
        tab.TextChanged+=(s,e)=>{
            if(!ending && remotePages.Contains(tab)){scopes[tab]="远程    "+tab.Text;if(tab==tabs.SelectedTab)UpdateStatus();}
        };
        RemoteCall(tab,"Sync",settings.follow);RemoteCall(tab,"Start");
    }
    internal void Drop(TabPage tab,bool force){
        if(tab==null||tab.IsDisposed)return;
        if(shells.TryGetValue(tab,out var link)){
            if(!force && link.Live && !Confirm("关闭 "+tab.Text+"？此会话中尚未完成的程序可能停止。"))return;
            link.Dispose();shells.Remove(tab);
        }
        if(remotePages.Contains(tab)){
            if(!force && (bool)RemoteCall(tab,"Active")&&!Confirm("断开此服务器？未完成的传输将停止，服务器上的程序可能继续运行。"))return;
            RemoteCall(tab,"Close");remotePages.Remove(tab);
        }
        var form=tab.Controls.OfType<Form>().FirstOrDefault();
        if(form is Tools t && t.Busy && !force){Status("请先停止面板中的任务。");return;}
        if(form!=null && !(form is Tools)&&!force){form.Close();return;}
        scopes.Remove(tab);tabs.TabPages.Remove(tab);tab.Dispose();
        if(tabs.TabCount==0){tabs.Visible=false;blank.Visible=true;UpdateStatus();}
    }

    [StructLayout(LayoutKind.Sequential)]struct Memory {
        internal uint size,percent;
        internal ulong physical,available,page,freePage,virt,freeVirt,extended;
    }
    [DllImport("kernel32.dll")] static extern bool GlobalMemoryStatusEx(ref Memory value);
    [DllImport("kernel32.dll")] static extern bool GetSystemTimes(out long idle,out long kernel,out long user);
    long lastIdle,lastTime;
    internal void Resources(){
        Room();
        var text=new TextBox{Multiline=true,ReadOnly=true,Dock=DockStyle.Fill,BorderStyle=BorderStyle.None,Font=new Font("Consolas",12)};
        var tab=new TabPage("  本机资源  "){Tag=text,Padding=new Padding(12)};
        tab.Controls.Add(text);Attach(tab,"本机资源   ·   仅此页可见时每秒采样");Sample(text);
    }
    void Sample(TextBox text){
        var mem=new Memory{size=(uint)Marshal.SizeOf(typeof(Memory))};
        if(!GlobalMemoryStatusEx(ref mem)||!GetSystemTimes(out long idle,out long kernel,out long user))return;
        long total=kernel+user;
        string cpu=lastTime>0 && total>lastTime?(100.0*(1-(double)(idle-lastIdle)/(total-lastTime))).ToString("F1")+" %":"采样中…";
        lastTime=total;lastIdle=idle;
        text.ForeColor=Ink;text.BackColor=Surface;
        text.Text=$"{Environment.MachineName}     {DateTime.Now:T}\r\n\r\nCPU      {cpu}\r\nRAM      {(mem.physical-mem.available)/1073741824.0:F1} / {mem.physical/1073741824.0:F1} GiB    {mem.percent} %";
    }
}
