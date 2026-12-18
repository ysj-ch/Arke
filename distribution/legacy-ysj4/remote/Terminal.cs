using System;
using System.IO;
using System.Linq;
using System.Drawing;
using System.Reflection;
using System.Threading.Tasks;
using System.Windows.Forms;
#if PANEL
using Gate=PanelPolicy;
#endif
using Microsoft.Web.WebView2.Core;
using Microsoft.Web.WebView2.WinForms;

// A WebView receives only terminal bytes. Profiles, file actions and credentials are native controls.
internal sealed class Terminal : UserControl {
    readonly WebView2 web=new WebView2{Dock=DockStyle.Fill,DefaultBackgroundColor=Color.FromArgb(16,27,44),AllowExternalDrop=false};
    readonly Label info=new Label{Dock=DockStyle.Fill,TextAlign=ContentAlignment.MiddleCenter,ForeColor=Color.White,Text="正在加载本地终端…"};
    readonly Timer timer=new Timer{Interval=25};
    readonly Link link;
    int waiting;
    internal bool Ready;
    internal event Action<string> DirectoryHint;
    internal event Action<string> Failure;
    internal event Action<string> Shortcut;
    internal event Action BecameReady;
    internal void Theme(bool dark,int size){
        if(!IsDisposed && Ready)web.CoreWebView2.PostWebMessageAsString((dark?"D":"L")+Math.Max(10,Math.Min(size,30)));
    }
    internal void EscapeToHost(bool enabled){
        if(Ready&&!IsDisposed)web.CoreWebView2.PostWebMessageAsString(enabled?"escOn":"escOff");
    }
    internal void ActivateTerminal(){
        if(!IsDisposed && Ready){web.Focus();web.CoreWebView2.PostWebMessageAsString("focus");}
    }
    internal Terminal(Link value){
        link=value;BackColor=Color.FromArgb(16,27,44);Controls.Add(web);Controls.Add(info);info.BringToFront();
        timer.Tick+=(s,e)=>Drain();
    }
    internal async Task Start(){
        try {
            var props=new CoreWebView2CreationProperties{
                UserDataFolder=Path.Combine(Gate.Data,"WebView"),
                IsInPrivateModeEnabled=true,
                AdditionalBrowserArguments="--disable-background-networking --disable-sync --disable-component-update --no-first-run --disable-extensions"
            };
            web.CreationProperties=props;
            await web.EnsureCoreWebView2Async(null);
            if(IsDisposed)return;
            var core=web.CoreWebView2;
            var prefs=core.Settings;
            prefs.AreDevToolsEnabled=false;prefs.AreHostObjectsAllowed=false;prefs.AreDefaultContextMenusEnabled=false;
            prefs.IsPasswordAutosaveEnabled=false;prefs.IsGeneralAutofillEnabled=false;prefs.AreDefaultScriptDialogsEnabled=false;
            prefs.AreBrowserAcceleratorKeysEnabled=false;prefs.IsStatusBarEnabled=false;
            string html;
            using(var source=new StreamReader(Assembly.GetExecutingAssembly().GetManifestResourceStream("terminal.html")))
                html=source.ReadToEnd();
            var localDocument="data:text/html;charset=utf-8;base64,"+Convert.ToBase64String(System.Text.Encoding.UTF8.GetBytes(html));
            bool first=true;
            core.NavigationStarting+=(s,e)=>{if(!first || (e.Uri!="about:blank" && e.Uri!=localDocument))e.Cancel=true;first=false;};
            core.NewWindowRequested+=(s,e)=>e.Handled=true;
            core.PermissionRequested+=(s,e)=>e.State=CoreWebView2PermissionState.Deny;
            core.DownloadStarting+=(s,e)=>e.Cancel=true;
            core.LaunchingExternalUriScheme+=(s,e)=>e.Cancel=true;
            core.AddWebResourceRequestedFilter("*",CoreWebView2WebResourceContext.All);
            core.WebResourceRequested+=(s,e)=>{
                e.Response=core.Environment.CreateWebResourceResponse(Stream.Null,403,"Blocked","Content-Type: text/plain");
            };
            core.ProcessFailed+=(s,e)=>Fail("终端渲染进程中断。请重新连接。");
            core.WebMessageReceived+=(s,e)=>{
                if(e.Source!="about:blank"||core.Source!="about:blank"||IsDisposed)return;
                try{Message(e.TryGetWebMessageAsString());}catch(Exception ex){Failure?.Invoke(ex.Message);}
            };
            core.NavigateToString(html);
            await Task.Delay(8000);
            if(!IsDisposed && !Ready)Fail("终端加载失败。请检查本机 WebView2 或改用外部终端。");
        }catch(Exception ex){if(!IsDisposed)Fail("WebView2 未就绪。"+ex.Message);}
    }
    internal static string PathHint(string input,string host){
        if(input.Length>3200 || !input.StartsWith("file://",StringComparison.Ordinal))return null;
        int slash=input.IndexOf('/',7);if(slash<0)return null;
        string name=input.Substring(7,slash-7);
        if(name.Length!=0 && name!="localhost" && !String.Equals(name,host,StringComparison.OrdinalIgnoreCase))return null;
        try{return Gate.Dir(input.Substring(slash));}catch(InvalidOperationException){return null;}
    }
    void Message(string msg){
        if(String.IsNullOrEmpty(msg)||msg.Length>16385)return;
        if(msg=="R"){Ready=true;info.Visible=false;timer.Start();if(Visible)web.Focus();BecameReady?.Invoke();return;}
        if(msg[0]=='Z'){
            var parts=msg.Substring(1).Split(',');
            if(parts.Length==2 && int.TryParse(parts[0],out var cols) && int.TryParse(parts[1],out var rows))link.Resize(cols,rows);
            return;
        }
        if(!Ready)return;
        if(msg=="A"){if(waiting>0)waiting--;return;}
        if(msg=="fold"||msg=="escape"){Shortcut?.Invoke(msg);return;}
        if(msg[0]=='C' && ContainsFocus && msg.Length>1)Clipboard.SetText(msg.Substring(1));
        if(msg[0]=='V' && ContainsFocus){
            string clip=Clipboard.GetText();
            if(clip.Length>16384 || clip.Any(c=>Char.IsControl(c) && c!='\t'&&c!='\r'&&c!='\n'))return;
            if((clip.Contains("\r")||clip.Contains("\n"))&&MessageBox.Show(this,"粘贴包含换行的文本可能立即运行命令，继续吗？","Arke",MessageBoxButtons.OKCancel,MessageBoxIcon.Warning,MessageBoxDefaultButton.Button2)!=DialogResult.OK)return;
            link.Send(clip);return;
        }
        if(msg[0]=='K')link.Send(msg.Substring(1));
        if(msg[0]=='P'){
#if PANEL
            var path=link.Hint(msg.Substring(1));
#else
            var path=PathHint(msg.Substring(1),link.Profile.Host);
#endif
            if(path!=null)DirectoryHint?.Invoke(path);
        }
    }
    void Drain(){
        try{
            if(!Ready || web.CoreWebView2?.Source!="about:blank")return;
            for(int i=0;i<24 && waiting<32 && link.Output.TryTake(out var block);i++){
                web.CoreWebView2.PostWebMessageAsString("B"+Convert.ToBase64String(block));waiting++;
            }
        }catch(Exception){Fail("终端不可用，请关闭并重新连接。");}
    }
    void Fail(string message){
#if PROBE
        Console.WriteLine("Terminal: "+message);
#endif
        Ready=false;timer.Stop();info.Text=message;info.Visible=true;info.BringToFront();Failure?.Invoke(message);
    }
    protected override void Dispose(bool disposing){
        if(disposing){timer.Stop();timer.Dispose();}
        base.Dispose(disposing);
    }
}
