using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using System.Threading;
using System.Drawing;
using System.Windows.Forms;
using System.Diagnostics;
using System.Collections.Generic;
using System.Web.Script.Serialization;
using Microsoft.Web.WebView2.WinForms;
using Microsoft.Web.WebView2.Core;

internal static class PanelProbe {
    static int checks;
    static string images;
    static PanelHost host;
    static string fault;
    static void Verify(bool pass,string reason){
        checks++;
        if(!pass || fault!=null)throw new Exception("FAIL "+reason+" "+fault+" "+host?.ProbeStatus);
    }
    static void Reject(Action fail,string name){
        bool rejected=false;try{fail();}catch{rejected=true;}Verify(rejected,name);
    }
    static void Pump(Func<bool> test,string why,int ms=15000){
        var w=Stopwatch.StartNew();
        while(!test() && fault==null && w.ElapsedMilliseconds<ms){Application.DoEvents();Thread.Sleep(15);}
        Verify(test(),why);
    }
    static void Delay(int ms){
        var w=Stopwatch.StartNew();while(w.ElapsedMilliseconds<ms){Application.DoEvents();Thread.Sleep(15);}
    }
    static void Render(string name,Terminal terminal=null){
        Delay(120);
        using(var bitmap=new Bitmap(host.Width,host.Height)){
            host.DrawToBitmap(bitmap,new Rectangle(Point.Empty,host.Size));
            if(terminal!=null){
                var view=terminal.Controls.OfType<WebView2>().First();
                using(var ms=new MemoryStream()){
                    var render=view.CoreWebView2.CapturePreviewAsync(CoreWebView2CapturePreviewImageFormat.Png,ms);
                    Pump(()=>render.IsCompleted,"terminal screenshot");
                    render.GetAwaiter().GetResult();ms.Position=0;
                    using(var image=Image.FromStream(ms))using(var g=Graphics.FromImage(bitmap)){
                        g.DrawImage(image,host.RectangleToClient(view.RectangleToScreen(view.ClientRectangle)));
                    }
                }
            }
            bitmap.Save(Path.Combine(images,name+".png"));
        }
    }
    static void Frame(int w,int h){
        host.Accept(new Packet{op="frame",rect=new[]{10,50,w,h,1400,810},scale=1});
        Application.DoEvents();
    }
    static string Text(Terminal terminal){
        var web=terminal.Controls.OfType<WebView2>().First();
        var script=web.CoreWebView2.ExecuteScriptAsync("Array.from({length:term.buffer.active.length},(_,i)=>term.buffer.active.getLine(i).translateToString(true)).join(' ')");
        Pump(()=>script.IsCompleted,"read terminal buffer");return script.GetAwaiter().GetResult();
    }
    [STAThread]static int Main(string[] args){
        try{
            Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
            Control.CheckForIllegalCrossThreadCalls=true;
            Application.ThreadException+=(s,e)=>{fault=e.Exception.ToString();Console.Error.WriteLine(fault);};
            images=args[0];string root=Tools.Base;
            Verify(Directory.Exists(Path.Combine(root,"data")),"portable profile required");
            var cwd=Directory.CreateDirectory(Path.Combine(root,"开发 Test")).FullName;
            var sub=Directory.CreateDirectory(Path.Combine(cwd,"A 'quoted' & B")).FullName;
            string sample=Path.Combine(cwd,"probe.txt");File.WriteAllText(sample,"Sample file");
            void Policy(string text)=>File.WriteAllText(Tools.Config,text);
            foreach(var text in new[]{"","mode=intranet\ntools=commands","mode=offline\ntools=commands","mode=manual\ntools=ssh","mode=manual\nmode=manual\ntools=commands","mode=manual\ntools=commands\ntools=commands"}){
                Policy(text);
                using(var l=new Link())Reject(()=>l.Start("cmd",cwd),"console disabled");
                Verify(!PanelPolicy.Enabled("remote",true),"SSH disabled");
            }
            var all="mode=manual\ntools="+String.Join(",",Catalog.Keys)+"\nhistory=0\n";
            Policy(all);
            Verify(LayoutChoice.Load().mode=="bottom","default layout");
            foreach(var m in new[]{"bottom","right","float"}){
                var saved=new LayoutChoice{mode=m,right=580,bottom=371,font=15};saved.Save();
                var read=LayoutChoice.Load();Verify(read.mode==m && read.right==580 && read.bottom==371 && read.font==15,"layout roundtrip");
            }
            var file=Path.Combine(PanelPolicy.Data,"layout.json");
            File.WriteAllText(file,"{malformed");Verify(LayoutChoice.Load().mode=="bottom","corrupt settings");
            File.WriteAllText(file,"{\"mode\":\"bad\",\"right\":-10,\"font\":10000}");
            Verify(LayoutChoice.Load().font==30 && LayoutChoice.Load().right==380 && LayoutChoice.Load().mode=="bottom","bound sizes");
            new LayoutChoice().Save();
            Verify(PanelHost.DropMode(new Point(790,300),Point.Empty,800,600)=="right","drag right");
            Verify(PanelHost.DropMode(new Point(300,590),Point.Empty,800,600)=="bottom","drag bottom");
            Verify(PanelHost.DropMode(new Point(888,490),Point.Empty,800,600)=="float","drag away");
            Verify(Link.WslArguments(@"\\wsl.localhost\Ubuntu-22.04\home\user dir").Contains("/home/user dir"),"WSL path");
            Reject(()=>Link.WslArguments(@"\\wsl$\--bad\test"),"bad WSL distribution");
            Reject(()=>Link.WslArguments(@"\\invalid\share"),"invalid UNC");
            Console.WriteLine("Policy, persistence, drag and WSL paths OK");
            var output=new List<string>();
            using(var owner=new Form{Size=new Size(1430,900),ShowInTaskbar=false,StartPosition=FormStartPosition.Manual,Location=new Point(-6500,-6000)}){
                owner.Show();Application.DoEvents();
                host=new PanelHost(owner.Handle,(uint)Process.GetCurrentProcess().Id,output.Add);
                var location=new Place{kind="local",path=cwd};
                Packet Request(string action)=>new Packet{op="open",location=location,action=action};
                host.Accept(Request("terminal"));Frame(1150,350);
                var p=host.Shell;var term=host.View;
                Pump(()=>term.Ready,"WebView2 ready",16000);Delay(2000);
                if(!p.AtPrompt)Console.WriteLine("Prompt state: "+p.Live+" "+p.Reason+" Screen: "+Text(term));
                Pump(()=>p.AtPrompt,"PowerShell prompt",4500);
                Console.WriteLine("PowerShell and real WebView2 ready");
                Verify(p.Live&&host.Visible&&host.Width==1150 && host.Height==350,"shown");
                p.Send("Write-Output ('arke-' + (6*7))\r");
                Pump(()=>p.AtPrompt && Text(term).Contains("arke-42"),"shell result");
                Render("bottom",term);
                p.Send("Write-Output 123");Delay(150);
                Verify(!p.Follow(sub),"partial input preserved");
                p.Send("\r");Pump(()=>p.AtPrompt,"command complete");
                p.Send("Start-Sleep -Milliseconds 950; Write-Output (3000+719)\r");
                host.Collapse();Verify(!host.Visible && !p.Follow(sub),"hidden and busy");
                Delay(1200);
                host.Accept(Request("toggle"));Frame(1150,350);
                Delay(1200);
                Pump(()=>p.AtPrompt && Text(term).Contains("3719"),"hidden task result",5000);
                Verify(p==host.Shell,"retained shell");
                host.Accept(new Packet{op="context",location=new Place{kind="local",path=sub},dark=true});
                Pump(()=>p.AtPrompt && p.Folder==sub,"folder follow");
                Console.WriteLine("Preserved partial input, hidden command, path with spaces and quotes OK");
                host.settings.follow=2;
                p.Send("Set-Location ..\r");
                Pump(()=>output.Contains("local "+cwd),"two-way folder follow");
                host.settings.follow=0;host.LayoutTo("right");Frame(520,710);
                Render("right",term);
                Verify(host.Width==520 && LayoutChoice.Load().mode=="right","right placement");
                host.LayoutTo("float");Frame(1080,0);
                Verify(host.Visible && host.Width>=420 && LayoutChoice.Load().mode=="float","float");
                host.LayoutTo("max");Frame(1100,590);Verify(host.expanded,"maximize");
                host.LayoutTo("max");Frame(1100,0);Verify(host.Visible&&!host.expanded,"restore");
                host.LayoutTo("bottom");Frame(1080,350);
                for(int i=0;i<24;i++){
                    bool side=i%2!=0;host.LayoutTo(side?"right":"bottom");
                    Frame(side?435+i:1024,side?660:320+i);
                    Verify(host.Visible && p.Live && term.Ready,"resize");
                }
                host.LayoutTo("bottom");Frame(1090,350);
                host.Accept(new Packet{op="context",location=location,blocked=true});
                Verify(!host.Visible,"modal blocks dock");
                host.Accept(new Packet{op="context",location=location});
                Verify(host.Visible,"modal restores dock");
                host.NewShell("cmd",cwd);var cmd=host.Shell;var cmdterm=host.View;
                Pump(()=>cmdterm.Ready,"cmd ready");cmd.Send("set /a 99*71\r");
                Pump(()=>Text(cmdterm).Contains("7029"),"cmd output");
                Verify(p.Live && cmd.Live && p!=cmd,"parallel tabs");
                host.RemoveCurrent();Verify(p.Live,"neighbor survives");
                Console.WriteLine("Bottom, right, detached, maximize, modal, 24 resizes, CMD tab OK");
                foreach(var op in new[]{"commands","search","preview","files","projects","disk","sync"}){
                    host.OpenTool(op,new Packet{selected=new[]{sample},query="probe"});
                    Frame(1040,390);Delay(150);Render(op);
                    Frame(435,560);Delay(60);Verify(host.Visible,"compact "+op);
                    host.RemoveCurrent();
                }
                Frame(1050,420);
                host.Serial();Delay(80);Render("serial");host.RemoveCurrent();
                host.Resources();Delay(80);Render("resources");host.RemoveCurrent();
                Verify(!AppDomain.CurrentDomain.GetAssemblies().Any(x=>x.GetName().Name=="Renci.SshNet"),"SSH not preloaded");
                if(args.Length>1)RemoteTest(int.Parse(args[1]),args[2]);
                host.LayoutTo("right");Frame(530,590);
                Policy("mode=offline\ntools=commands,serial");
                Pump(()=>host.ending,"revocation",4000);
                Verify(!p.Live && LayoutChoice.Load().mode=="right","revoke and remember");
                Console.WriteLine("Tools, serial, local resources, policy revocation and teardown OK");
                host.Dispose();owner.Close();
            }
            Console.WriteLine(checks+" dock checks passed");
            return 0;
        }catch(Exception e){Console.Error.WriteLine(e);return 1;}
    }
    static void RemoteTest(int port,string fingerprint){
        var server=new Place{kind="sftp",host="127.0.0.1",port=port,user="fixture",path="/work"};
        string dir=Path.Combine(Tools.Base,"data","remote");
        Directory.CreateDirectory(dir);
        var book=new JavaScriptSerializer().Serialize(new{Pins=new Dictionary<string,string>{{"[127.0.0.1]:"+port,"ssh-ed25519 "+fingerprint}}});
        File.WriteAllBytes(Path.Combine(dir,"book.dat"),System.Security.Cryptography.ProtectedData.Protect(Encoding.UTF8.GetBytes(book),null,System.Security.Cryptography.DataProtectionScope.CurrentUser));
        using(var timer=new System.Windows.Forms.Timer{Interval=100}){
            timer.Tick+=(s,e)=>{
                var login=Application.OpenForms.Cast<Form>().FirstOrDefault(f=>f.Text.Contains("连接服务器"));
                if(login==null)return;
                timer.Stop();
                var input=All(login).OfType<TextBox>().Single(x=>x.UseSystemPasswordChar);input.Text=Environment.GetEnvironmentVariable("ARKE_FIXTURE");
                ((Button)login.AcceptButton).PerformClick();
            };
            host.Collapse(false);
            host.Accept(new Packet{op="open",action="terminal",location=server});
            Verify(!host.Visible,"wait for a valid frame before first login");
            timer.Start();Frame(1100,450);
            Verify(host.Visible,"first SSH login anchored to panel");
        }
        Pump(()=>host.Current.Text.Contains("fixture@") && All(host.Current).OfType<WebView2>().Any(v=>v.CoreWebView2!=null)
            && All(host.Current).OfType<ListView>().Any(x=>x.Items.Count>0),"optional remote runtime",24000);
        host.Open(new Packet{location=server,action="tools"});
        Frame(1150,510);Render("sftp");
        Delay(1100);
        Verify(host.Current.Text.Contains("fixture@"),"survived live terminal resize");
        host.Open(new Packet{location=server,action="commands"});Render("remote-jobs");
        host.Open(new Packet{location=server,action="terminal"});
        Delay(750);Verify(host.Current.Text.Contains("fixture@"),"remote still active");
        host.RemoveCurrent();Console.WriteLine("Real optional SSH assembly, login, dual pane, history and terminal tabs OK");
    }
    static IEnumerable<Control> All(Control c){
        foreach(Control sub in c.Controls){yield return sub;foreach(var child in All(sub))yield return child;}
    }
}
internal sealed partial class PanelHost {
    internal string ProbeStatus=>status.Text;
    internal TabPage Current=>tabs.SelectedTab;
    internal Link Shell=>shells[tabs.SelectedTab];
    internal Terminal View=>tabs.SelectedTab.Controls.OfType<Terminal>().Single();
    internal void RemoveCurrent()=>Drop(tabs.SelectedTab,true);
}
