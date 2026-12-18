// Exercise the shipped WinExe and its anonymous pipes in an isolated portable directory.
using System;
using System.IO;
using System.Text;
using System.Threading;
using System.Diagnostics;
using System.Drawing;
using System.Web.Script.Serialization;
using System.Windows.Forms;

static class PanelDriver {
    static JavaScriptSerializer json=new JavaScriptSerializer();
    static void WaitUntil(Func<bool> ok,string step,int ms){
        var w=Stopwatch.StartNew();
        while(!ok() && w.ElapsedMilliseconds<ms){Application.DoEvents();Thread.Sleep(10);}
        if(!ok())throw new Exception(step);
    }
    static void Run(Form owner, string mode, string expected, bool revoke){
        File.WriteAllText("network.ini","mode="+mode+"\ntools=commands,search\nhistory=0\n");
        var info=new ProcessStartInfo(Path.GetFullPath("ArkePanel.exe"),owner.Handle.ToInt64()+" "+Process.GetCurrentProcess().Id);
        info.UseShellExecute=false;info.CreateNoWindow=true;
        info.RedirectStandardInput=info.RedirectStandardOutput=true;
        using(var p=Process.Start(info)){
            try{
                var output=p.StandardOutput;
                using(var input=new StreamWriter(p.StandardInput.BaseStream,new UTF8Encoding(false))){
                    input.AutoFlush=true;
                    var place=new{kind="local",path=Directory.GetCurrentDirectory()};
                    for(int n=0;n<3;n++){
                        var message=output.ReadLineAsync();
                        input.WriteLine(json.Serialize(new{op="open",action=n>0?"toggle":revoke?"terminal":"tools",location=place,dark=n>0}));
                        input.WriteLine(json.Serialize(new{op="context",location=place,dark=n>0}));
                        input.WriteLine(json.Serialize(new{op="frame",rect=new[]{10,50,1030,362,1250,780},scale=1}));
                        WaitUntil(()=>message.IsCompleted,"missing layout response",10000);
                        if(message.Result!=expected)throw new Exception("unexpected panel output "+message.Result);
                        var timer=Stopwatch.StartNew();
                        WaitUntil(()=>timer.ElapsedMilliseconds>(n==0?2600:170),"waiting for UI",5000);
                        if(p.HasExited)throw new Exception("unexpected exit "+p.ExitCode);
                        if(n<2)input.WriteLine("{\"op\":\"hide\"}");
                    }
                    if(revoke){
                        File.WriteAllText("network.ini","mode=offline\ntools=search\n");
                        WaitUntil(()=>p.HasExited,"policy revocation timeout",9000);
                    }
                }
                WaitUntil(()=>p.HasExited,"pipe closure timeout",9000);
                if(p.ExitCode!=0)throw new Exception("exit "+p.ExitCode);
                Console.WriteLine(mode+" "+expected+" / 3 open and re-open cycles / "+(revoke?"revocation":"EOF")+" passed");
            }finally{if(!p.HasExited)p.Kill();}
        }
    }
    [STAThread]static int Main(){
        try{
            if(!Directory.Exists("data")||!File.Exists("ArkePanel.exe"))return 5;
            using(var owner=new Form{ShowInTaskbar=false,StartPosition=FormStartPosition.Manual,
                Location=new Point(-6600,-6000),Size=new Size(1250,780)}){
                owner.Show();Application.DoEvents();
                Run(owner,"manual","bottom 326",true);
                var layout=Path.Combine("data","tools","Panel","layout.json");
                Directory.CreateDirectory(Path.GetDirectoryName(layout));
                File.WriteAllText(layout,"{\"mode\":\"right\",\"right\":551}");
                Run(owner,"offline","right 551",false);
                File.WriteAllText(layout,"{invalid");
                Run(owner,"intranet","bottom 326",false);
            }
            return 0;
        }catch(Exception e){Console.Error.WriteLine(e);return 1;}
    }
}
