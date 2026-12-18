using System;
using System.IO;
using System.Diagnostics;
using System.Drawing;
using System.Linq;
using System.Windows.Forms;
using System.Web.Script.Serialization;

// Loaded from the optional, verified Remote package on an explicit user action.
// No credentials, commands or private key paths cross the Explorer protocol.
public static class DockExport {
    public static TabPage LoginPage(Form owner,string local,string host,int port,string user,string folder,Action<string> notify){
        Gate.Demand();Gate.Local(local);
        Profile p=String.IsNullOrEmpty(host)?null:new Profile{Host=host,Name=host,User=user,Port=port,Folder=folder};
        using(var login=new Login(p)){
            if(login.Box.ShowDialog(owner)!=DialogResult.OK)return null;
            return new Desk(login.Value,local,true){StartSecret=login.TakePassword(),StartKey=login.Key,DockNotify=notify};
        }
    }
    public static object Dispatch(TabPage page,string action,object[] args)=>((Desk)page).HostAction(action,args);
}

internal sealed partial class Desk {
    internal string StartSecret,StartKey;
    internal Action<string> DockNotify;
    TabPage transferPage;
    readonly ListBox activity=new ListBox{Dock=DockStyle.Fill,HorizontalScrollbar=true,BorderStyle=BorderStyle.None,IntegralHeight=false};
    int syncMode,hostFont=14;
    bool hostDark=true,escapeHost;
    internal void RecordJob(string text){
        if(DockNotify==null||ended)return;
        activity.Items.Insert(0,DateTime.Now.ToString("HH:mm:ss")+"    "+text);
        while(activity.Items.Count>150)activity.Items.RemoveAt(activity.Items.Count-1);
    }
    void InitDock(){
        transferPage=new TabPage(" SFTP 文件 ");
        transferPage.Controls.Add(files);
        var log=new TabPage(" 任务记录 ");log.Controls.Add(activity);
        lower.TabPages.AddRange(new[]{consolePage,transferPage,actionsPage,monitorPage,log});
        var line=Ui.Bar();
        line.Controls.AddRange(new Control[]{
            Ui.Button("终端 cd",()=>SendCommand(Gate.Cd(remote))),
            Ui.Button("Bash 联动",()=>{if(SendCommand(Link.FollowHook))follow.Checked=true;}),
            Ui.Button("在 Arke 浏览",OpenNative),
            Ui.Button("断开",Disconnect)
        });
        consolePage.Controls.Add(line);
        lower.SelectedIndexChanged+=(s,e)=>{if(lower.SelectedTab==consolePage)FocusConsole();};
        files.SizeChanged+=(s,e)=>{
            var orientation=files.Width<760?Orientation.Horizontal:Orientation.Vertical;
            if(files.Orientation!=orientation){files.Orientation=orientation;}
            var span=orientation==Orientation.Horizontal?files.Height:files.Width;
            if(span>80)files.SplitterDistance=span/2;
        };
        actionsPage.AutoScroll=true;transferPage.AutoScroll=true;
        files.MinimumSize=new Size(440,260);
        Controls.Add(lower);
    }
    void OpenNative(){
        Gate.Demand();
        var host=Profile.Host.Contains(":")?"["+Profile.Host+"]":Profile.Host;
        var url="sftp://"+Uri.EscapeDataString(Profile.User)+"@"+host+":"+Profile.Port+
            String.Join("/",Gate.Dir(remote).Split('/').Select(Uri.EscapeDataString));
        Gate.Require(!url.Contains("\"")&&!url.Contains("\\"),"无效的 SFTP 位置。");
        if(!Ui.Confirm("在 Arke 文件区打开此 SFTP 地址？文件浏览会独立登录，请核对指纹。\n\n"+url))return;
        using(Process.Start(new ProcessStartInfo(Path.Combine(Gate.Root,"arke.exe"),"\""+url+"\""){UseShellExecute=false,WorkingDirectory=Gate.Root})){}
    }
    void NotifyPath(){
        if(DockNotify==null || !Visible || !up || ended)return;
        var data=new JavaScriptSerializer().Serialize(new{host=Profile.Host,user=Profile.User,port=Profile.Port,path=remote});
        DockNotify("server "+data);
    }
    internal object HostAction(string action,object[] values){
        switch(action){
            case "Matches":return !ended && Profile.Host.Equals((string)values[0],StringComparison.OrdinalIgnoreCase)
                && Profile.Port==(int)values[1] && Profile.User==(string)values[2];
            case "Start":{
                var secret=StartSecret;var key=StartKey;
                StartSecret=StartKey=null;
                Text="SSH  ·  "+Profile.Account;
                Start(secret,key);break;
            }
            case "Active":return Active;
            case "Close":End();break;
            case "Sync":syncMode=(int)values[0];follow.Checked=syncMode==2;break;
            case "Reveal":NotifyPath();break;
            case "Select":{
                lower.SelectedTab=(string)values[0]=="commands"?actionsPage:(string)values[0]=="tools"?transferPage:consolePage;
                if((int)values[2]!=0)FollowFromHost((string)values[1]);
                break;
            }
            case "Follow":FollowFromHost((string)values[0]);break;
            case "Focus":FocusConsole();break;
            case "Style":{
                hostDark=(bool)values[0];hostFont=(int)values[1];escapeHost=(bool)values[2];
                ThemeDock(this);break;
            }
        }
        return null;
    }
    void FollowFromHost(string path){
        if(!up||ended||syncMode==0||busy||!Visible||remote==path)return;
        // Browsing is safe. There is no trustworthy shell-idle indication over SSH.
        // Never inject cd into an editor or a shell based on server-provided bytes.
        Browse(path,false);
    }
    void FocusConsole(){
        if(lower.SelectedTab==consolePage)consolePage.Controls.OfType<Terminal>().FirstOrDefault()?.ActivateTerminal();
    }
    void ThemeDock(Control c){
        if(c is Terminal terminal){terminal.Theme(hostDark,hostFont);terminal.EscapeToHost(escapeHost);return;}
        c.BackColor=hostDark?Color.FromArgb(35,38,45):Color.FromArgb(248,249,252);
        c.ForeColor=hostDark?Color.FromArgb(231,236,243):Ui.Ink;
        if(c is Button b){b.ForeColor=hostDark?Color.LightSkyBlue:Ui.Blue;b.FlatAppearance.BorderColor=hostDark?Color.FromArgb(73,82,96):Color.FromArgb(217,224,234);}
        foreach(Control child in c.Controls)ThemeDock(child);
    }
}
