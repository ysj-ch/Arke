using System;
using System.Collections.Generic;
using System.Drawing;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading.Tasks;
using System.Web.Script.Serialization;
using System.Windows.Forms;

internal sealed class Place {
    public string kind {get;set;}
    public string path {get;set;}
    public string host {get;set;}
    public int port {get;set;}
    public string user {get;set;}
    internal bool Wsl=>kind=="local" && path!=null && (path.StartsWith(@"\\wsl.localhost\",StringComparison.OrdinalIgnoreCase)||path.StartsWith(@"\\wsl$\",StringComparison.OrdinalIgnoreCase));
    internal string Dir()=>kind=="local"&&!Wsl?Tools.Folder(path):throw new InvalidOperationException("请在本机目录中打开。");
}
internal sealed class Packet {
    public string op {get;set;}
    public string action {get;set;}
    public Place location {get;set;}
    public Place peer {get;set;}
    public bool dark {get;set;}
    public bool blocked {get;set;}
    public string[] selected {get;set;}
    public string query {get;set;}
    public int[] rect {get;set;}
    public float scale {get;set;}
}

internal static class PanelPolicy {
    internal static readonly string Data=Path.Combine(Tools.Data,"Panel");
    internal static string Signature(){
        try{
            var lines=File.ReadAllLines(Tools.Config);
            var mode=lines.Single(x=>x.StartsWith("mode=",StringComparison.Ordinal));
            var tools=lines.Single(x=>x.StartsWith("tools=",StringComparison.Ordinal));
            if(mode!="mode=manual" && mode!="mode=offline" && mode!="mode=intranet")return null;
            if(Catalog.Enabled(tools.Substring(6)).Count==0)return null;
            return mode+"\n"+tools;
        }catch{return null;}
    }
    internal static bool Enabled(string key,bool external=false){
        var data=Signature();
        return data!=null && (!external || Build.Max==2 && data.StartsWith("mode=manual\n",StringComparison.Ordinal))
            && Catalog.Enabled(data.Split('\n')[1].Substring(6)).Contains(key);
    }
    internal static void Demand(string key,bool external){
        Tools.Check(Enabled(key,external),"该功能未启用或当前联网模式不允许。请在「网络与隐私 → 选择工具组件」中设置。");
    }
    internal static string Dir(string path){return path;}
}
internal sealed class LayoutChoice {
    public string mode {get;set;}="bottom";
    public int bottom {get;set;}=326;
    public int right {get;set;}=526;
    public int x {get;set;}=int.MinValue;
    public int y {get;set;}
    public int width {get;set;}=960;
    public int height {get;set;}=580;
    public int font {get;set;}=14;
    public int follow {get;set;}=1;
    public bool escape {get;set;}
    static string FileName=>Path.Combine(PanelPolicy.Data,"layout.json");
    internal static int Clamp(int value,int min,int max)=>Math.Max(min,Math.Min(max,value));
    internal void Bound(){
        if(!new[]{"bottom","right","float"}.Contains(mode))mode="bottom";
        bottom=Clamp(bottom,250,1600);right=Clamp(right,380,1900);
        width=Clamp(width,420,3840);height=Clamp(height,250,2160);font=Clamp(font,10,30);follow=Clamp(follow,0,2);
        if(x<-30000||y<-30000||x>30000||y>30000)x=int.MinValue;
    }
    internal static LayoutChoice Load(){
        try{
            if(new FileInfo(FileName).Length<2048){
                var settings=new JavaScriptSerializer().Deserialize<LayoutChoice>(File.ReadAllText(FileName));
                settings.Bound();return settings;
            }
        }catch{}
        return new LayoutChoice();
    }
    internal void Save(){
        Bound();Directory.CreateDirectory(PanelPolicy.Data);
        string tmp=FileName+"."+Guid.NewGuid().ToString("N");
        try{
            File.WriteAllText(tmp,new JavaScriptSerializer().Serialize(this),new UTF8Encoding(false));
            if(File.Exists(FileName))File.Replace(tmp,FileName,null);else File.Move(tmp,FileName);
        }finally{if(File.Exists(tmp))File.Delete(tmp);}
    }
}

internal sealed partial class PanelHost : Form, IMessageFilter {
    [DllImport("user32.dll")]static extern bool ClientToScreen(IntPtr w,ref Point p);
    [DllImport("user32.dll")]static extern bool IsIconic(IntPtr w);
    [DllImport("user32.dll")]static extern bool IsWindowVisible(IntPtr w);
    [DllImport("user32.dll")]static extern bool SetForegroundWindow(IntPtr w);
    [DllImport("user32.dll")]static extern uint GetWindowThreadProcessId(IntPtr handle,out uint pid);
    sealed class OwnerRef:IWin32Window {public IntPtr Handle{get;set;}}
    readonly OwnerRef main;
    readonly uint parent;
    readonly string security;
    readonly Timer watch=new Timer{Interval=32};
    readonly Action<string> send;
    readonly JavaScriptSerializer serializer=new JavaScriptSerializer{MaxJsonLength=1500000,RecursionLimit=10};
    internal readonly LayoutChoice settings=LayoutChoice.Load();
    internal bool expanded,shown,obscured,dark,ending;
    bool moving,resizing,moveStarted,frameReady;
    int[] rect;
    float scale=1;
    int checks;
    Point anchor;
    Rectangle from;
    internal Place current;
    Packet pendingLogin;
    DateTime settle;
    string DisplayMode=>expanded?"max":settings.mode;
    internal static bool Matches(IntPtr hwnd,uint pid)=>hwnd!=IntPtr.Zero && pid!=0 && GetWindowThreadProcessId(hwnd,out uint actual)!=0 && actual==pid;
    internal PanelHost(IntPtr hwnd,uint pid,Action<string> output){
        main=new OwnerRef{Handle=hwnd};parent=pid;send=output;
        security=PanelPolicy.Signature();Tools.Check(security!=null,"面板已禁用");
        Text="Arke  ·  终端与工具";Font=new Font("Microsoft YaHei UI",9.25f);
        FormBorderStyle=FormBorderStyle.None;ShowInTaskbar=false;StartPosition=FormStartPosition.Manual;
        Size=new Size(970,340);AutoScaleMode=AutoScaleMode.None;
        BuildBar();
        watch.Tick+=(s,e)=>Safe(TickHost);
        Application.AddMessageFilter(this);
        FormClosing+=(s,e)=>{if(!ending && e.CloseReason==CloseReason.UserClosing){e.Cancel=true;Collapse();}};
        Shown+=(s,e)=>{if(shown)FocusSession();};
        watch.Start();
    }
    internal void ReadCommands(Stream input){
        var handle=Handle;
        Task.Run(()=>{
            try{
                using(var reader=new StreamReader(input,new UTF8Encoding(false,true))){
                    string line;
                    while((line=reader.ReadLine())!=null && !ending){
                        if(line.Length>1500000)continue;
                        var message=new JavaScriptSerializer{MaxJsonLength=1500000,RecursionLimit=10}.Deserialize<Packet>(line);
                        if(message!=null)BeginInvoke((Action)(()=>Safe(()=>Accept(message))));
                    }
                }
            }catch{}
            try{BeginInvoke((Action)Quit);}catch{}
        });
    }
    internal void Accept(Packet m){
        if(ending)return;
        switch(m.op){
            case "hide":Collapse(false);break;
            case "open":
                if(!shown){shown=true;frameReady=false;NotifyLayout();}
                pendingLogin=null;current=m.location;ApplyTheme(m.dark);
                if(m.action=="toggle" && tabs.TabCount>0)FocusSession();
                else if(!Visible && (m.action=="remote" || m.location?.kind=="sftp"))pendingLogin=m;
                else Open(m);
                break;
            case "context":
                current=m.location;obscured=m.blocked;ApplyTheme(m.dark);
                settle=DateTime.UtcNow.AddMilliseconds(420);
                break;
            case "frame":
                if(m.rect==null||m.rect.Length!=6||m.scale<0.5f||m.scale>8f)return;
                rect=m.rect;scale=m.scale;frameReady=true;
                break;
        }
        PositionPanel();
    }
    internal void NotifyLayout(){
        send(DisplayMode+" "+(settings.mode=="right"?settings.right:settings.bottom));
    }
    internal void LayoutTo(string mode){
        if(mode=="max"){expanded=!expanded;}
        else{expanded=false;settings.mode=mode;settings.Bound();}
        UpdateEdge();NotifyLayout();Save();
        PositionPanel();
    }
    void Save(){try{settings.Save();}catch{Status("布局未能保存，当前窗口仍可使用。");}}
    internal void Collapse(bool notify=true){
        pendingLogin=null;shown=false;Hide();if(notify)send("hide");SetForegroundWindow(main.Handle);
    }
    void TickHost(){
        if(ending)return;
        if(!Matches(main.Handle,parent)){Quit();return;}
        if(++checks>=25){
            checks=0;
            if(PanelPolicy.Signature()!=security){Quit();return;}
            CheckSessions();
        }
        PositionPanel();
        if(Visible && settle!=default && DateTime.UtcNow>=settle){
            settle=default;FollowFolder();
        }
    }
    void PositionPanel(){
        if(moving||resizing||ending)return;
        bool detached=DisplayMode=="float";
        bool available=shown && frameReady && !obscured && IsWindowVisible(main.Handle) && !IsIconic(main.Handle);
        if(!available || (!detached&&(rect[2]<100||rect[3]<80))){
            if(Visible)Hide();return;
        }
        Rectangle target;
        if(detached){
            var work=Screen.FromHandle(main.Handle).WorkingArea;
            target=new Rectangle(settings.x,settings.y,settings.width,settings.height);
            if(settings.x==int.MinValue||!Screen.AllScreens.Any(scr=>Rectangle.Intersect(scr.WorkingArea,target).Width>=240 && scr.WorkingArea.Contains(target.Location))){
                target.Width=Math.Min(target.Width,work.Width);target.Height=Math.Min(target.Height,work.Height);
                target.X=work.X+(work.Width-target.Width)/2;target.Y=work.Y+(work.Height-target.Height)/2;
            }
        }else{
            var origin=new Point(rect[0],rect[1]);
            if(!ClientToScreen(main.Handle,ref origin))return;
            target=new Rectangle(origin,new Size(rect[2],rect[3]));
        }
        if(Bounds!=target)Bounds=target;
        if(!Visible){Show(main);FocusSession();}
        // The login dialog needs a visible owner even on the first request from the sidebar.
        if(pendingLogin!=null){
            var request=pendingLogin;pendingLogin=null;
            Open(request);
        }
    }
    void UpdateEdge(){
        edge.Dock=DisplayMode=="right"?DockStyle.Left:DisplayMode=="float"?DockStyle.Bottom:DockStyle.Top;
        edge.Width=edge.Height=5;
        edge.Cursor=DisplayMode=="right"?Cursors.SizeWE:DisplayMode=="float"?Cursors.SizeNWSE:Cursors.SizeNS;
        edge.Visible=!expanded;layoutButton.Text=expanded?"还原":settings.mode=="float"?"独立":settings.mode=="right"?"右侧":"底部";
        // A vertical strip must not change the parent's height.
        if(edge.Dock==DockStyle.Left)edge.Width=5;else edge.Height=5;
    }
    void StartDrag(Control c,bool sizing,MouseEventArgs e){
        if(e.Button!=MouseButtons.Left)return;
        c.Capture=true;anchor=Cursor.Position;from=Bounds;resizing=sizing;moving=!sizing;moveStarted=false;
    }
    void Drag(){
        Point p=Cursor.Position;
        int dx=p.X-anchor.X,dy=p.Y-anchor.Y;
        if(moving && (moveStarted||Math.Abs(dx)+Math.Abs(dy)>7)){
            moveStarted=true;
            var pt=new Point();ClientToScreen(main.Handle,ref pt);
            var mode=DropMode(p,pt,rect[4],rect[5]);
            status.Text=mode=="right"?"松开停靠右侧":mode=="bottom"?"松开停靠底部":"松开成为独立窗口";
            Location=new Point(from.X+dx,from.Y+dy);
        }
        if(!resizing)return;
        if(settings.mode=="float"){Width=Math.Max(420,from.Width+dx);Height=Math.Max(250,from.Height+dy);}
        else{
            if(settings.mode=="right")settings.right=(int)((from.Width-dx)/scale);
            else settings.bottom=(int)((from.Height-dy)/scale);
            settings.Bound();NotifyLayout();
            resizing=false;PositionPanel();resizing=true;
        }
    }
    internal static string DropMode(Point p,Point origin,int w,int h){
        var x=p.X-origin.X;var y=p.Y-origin.Y;
        if(x<0 || y<0 || x>w || y>h)return "float";
        if(y>h-Math.Min(h/4,115))return "bottom";
        return x>w-Math.Min(w/4,140)?"right":"float";
    }
    void FinishDrag(Control c){
        if(!resizing&&!moving)return;
        bool move=moving && moveStarted;moving=resizing=false;c.Capture=false;
        if(move){
            var pt=new Point();ClientToScreen(main.Handle,ref pt);
            var mode=DropMode(Cursor.Position,pt,rect[4],rect[5]);
            if(mode=="float"){settings.x=Cursor.Position.X-80;settings.y=Cursor.Position.Y-20;}
            LayoutTo(mode);UpdateStatus();
        }else{
            if(settings.mode=="float"){settings.width=Width;settings.height=Height;}Save();
        }
    }
    public bool PreFilterMessage(ref Message m){
        if(ending||!Visible||!Enabled||Form.ActiveForm!=this)return false;
        if((m.Msg==0x100||m.Msg==0x104) && (m.LParam.ToInt64()&(1L<<30))==0){
            if((Keys)m.WParam.ToInt32()==Keys.F12 && ModifierKeys==Keys.Alt){Collapse();return true;}
            if(settings.escape && (Keys)m.WParam.ToInt32()==Keys.Escape){SetForegroundWindow(main.Handle);return true;}
        }
        return false;
    }
    internal void Quit(){
        if(ending)return;ending=true;watch.Stop();Application.RemoveMessageFilter(this);
        foreach(TabPage tab in tabs.TabPages.Cast<TabPage>().ToArray())Drop(tab,true);
        Close();Application.ExitThread();
    }
    protected override void Dispose(bool disposing){
        if(disposing){Application.RemoveMessageFilter(this);watch.Dispose();}base.Dispose(disposing);
    }
}
internal static class PanelApp {
    [DllImport("user32.dll")]internal static extern bool SetProcessDpiAwarenessContext(IntPtr mode);
    [STAThread]static int Main(string[] args){
        if(args.Length!=2||!long.TryParse(args[0],out var value)||!uint.TryParse(args[1],out var pid))return 2;
        var hwnd=new IntPtr(value);
        if(!PanelHost.Matches(hwnd,pid)||PanelPolicy.Signature()==null)return 3;
        try{
            using(var p=Process.GetProcessById((int)pid))
                if(!Tools.Paths.Equals(p.MainModule.FileName,Path.Combine(Tools.Base,"arke.exe")))return 3;
            try{SetProcessDpiAwarenessContext(new IntPtr(-4));}catch(EntryPointNotFoundException){}
            Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
            using(var output=new StreamWriter(Console.OpenStandardOutput(),new UTF8Encoding(false)){AutoFlush=true})
            using(var pane=new PanelHost(hwnd,pid,msg=>output.WriteLine(msg))){
                Application.ThreadException+=(s,e)=>pane.Status(e.Exception.Message);
                pane.ReadCommands(Console.OpenStandardInput());Application.Run();
            }
            return 0;
        }catch{return 1;}
    }
}
