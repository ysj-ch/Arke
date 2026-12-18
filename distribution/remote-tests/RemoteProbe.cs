using System;
using System.IO;
using System.Text;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Diagnostics;
using System.Windows.Forms;
using System.Drawing;
using System.Collections.Generic;

internal static class RemoteProbe {
    static int checks;
    static string images;
    static readonly CancellationToken token=CancellationToken.None;
    static void Ok(bool ok,string test){checks++;if(!ok)throw new Exception("FAIL "+test);}
    static void Reject(Action test,string name){
        try{test();}catch(Exception){checks++;return;}
        throw new Exception("Not rejected: "+name);
    }
    static void Pump(Func<bool> ready,int timeout=12000){
        var clock=Stopwatch.StartNew();
        while(!ready()&&clock.ElapsedMilliseconds<timeout){Application.DoEvents();Thread.Sleep(20);}
        Ok(ready(),"UI / transport timeout");
    }
    static void Render(Form window,string name){
        window.ShowInTaskbar=false;window.StartPosition=FormStartPosition.Manual;window.Location=new Point(-6000,-6000);
        window.Show();Application.DoEvents();
        using(var b=new Bitmap(window.Width,window.Height)){
            window.DrawToBitmap(b,new Rectangle(Point.Empty,window.Size));b.Save(Path.Combine(images,name+".png"));
        }
    }
    static void WritePolicy(string value)=>File.WriteAllText(Path.Combine(Gate.Root,"network.ini"),value);
    [STAThread] static int Main(string[] args){
        try{
            Control.CheckForIllegalCrossThreadCalls=true;Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
            images=args[2];
            string root=Gate.Root;
            var local=Path.Combine(root,"local");
            var p=new Profile{Host="127.0.0.1",Name="Linux 测试设备",User="fixture",Port=int.Parse(args[0]),Folder="/work"}.Valid();
            string pass=Environment.GetEnvironmentVariable("ARKE_FIXTURE");
            foreach(string mode in new[]{"","mode=offline\ntools=remote","mode=intranet\ntools=remote","mode=manual\ntools=ssh","mode=manual\ntools=remote\nmode=manual"}){
                WritePolicy(mode);Ok(!Gate.Allowed(),"policy");
                Reject(()=>new Link(p).Connect(pass,"",_=>true,token),"deny before connect");
            }
            WritePolicy("mode=manual\ntools=remote,serial");
            foreach(var bad in new[]{"CON","..","a/../b","C:ads","x\\y","test.","NUL.txt","COM1","/escape","\0","a\r\n"})Reject(()=>Gate.SafeLeaf(bad),"Windows names");
            Reject(()=>Gate.Local(@"\\invalid\share"),"reject share");
            Reject(()=>Gate.Dir("/../escape"),"reject parent");
            Ok(Gate.Cd("/it's here")=="cd '/it'\\''s here'","POSIX quotes");
            Ok(Terminal.PathHint("file://localhost/work","host")=="/work" && Terminal.PathHint("file://other/test","host")==null,"follow");
            for(int i=0;i<180;i++){
                var part=new string((char)('A'+i%26),i+1);
                Ok(Gate.Dir("/"+part)=="/"+part && Link.Parent("/"+part)=="/","path roundtrip");
            }
            Book.Open(b=>b.Profiles.Add(p));Ok(Book.Open().Profiles.Single().Account==p.Account,"profile");
            Ok(!Book.Remember(p,"/work","echo --password sample"),"sensitive history");
            Ok(Book.Remember(p,"/work","make -j4")&&Book.Remember(p,"/work","make -j4"),"history");
            Ok(Book.Open().History.Count==1 && !Encoding.UTF8.GetString(File.ReadAllBytes(Book.FileName)).Contains("make -j4"),"protected history");
            Ok(SerialDesk.Encode("A0 0f",true,0).SequenceEqual(new byte[]{160,15}),"HEX");
            Reject(()=>SerialDesk.Encode("abc",true,0),"odd HEX");Reject(()=>SerialDesk.Encode("ZZ",true,0),"invalid HEX");
            for(int n=0;n<256;n++){
                byte[] block={(byte)n};
                var line=SerialDesk.Decode(block,true,Encoding.UTF8.GetDecoder());
                Ok(SerialDesk.Encode(line,true,0).SequenceEqual(block),"serial hex roundtrip");
            }
            var decoder=Encoding.UTF8.GetDecoder();
            var bytes=SerialDesk.Encode("串口",false,3);
            Ok(SerialDesk.Decode(bytes.Take(1).ToArray(),false,decoder)+SerialDesk.Decode(bytes.Skip(1).ToArray(),false,decoder)=="串口\r\n","serial split utf8");
            File.WriteAllText(Path.Combine(root,"monitor.sh"),Link.MonitorScript,new UTF8Encoding(false));
            File.WriteAllText(Path.Combine(root,"hook.sh"),Link.FollowHook,new UTF8Encoding(false));
            using(var login=new Login(p)){Render(login.Box,"login");login.Box.Close();}
            using(var serial=new SerialDesk()){Render(serial,"serial");serial.Close();}
            Console.WriteLine("Profiles, policy, input, serial and dialog tests OK");
            using(var denied=new Link(p))Reject(()=>denied.Connect(pass,"",_=>false,token),"declined host key");
            Ok(Book.Open().Pins.Count==0,"decline saved nothing");
            using(var link=new Link(p)){
                int prompts=0;
                link.Connect(pass,"",fp=>{prompts++;return fp.EndsWith(args[1]);},token);
                Ok(prompts==1 && link.Live,"shared pin");
                Console.WriteLine("SSH, SFTP and host pin established");
                link.Send("echo case1\n");var reply="";
                Pump(()=>{while(link.Output.TryTake(out var val))reply+=Encoding.UTF8.GetString(val);return reply.Contains("reply: echo case1");});
                var entries=link.List("/work",token);Ok(entries.Count==2,"listing");
                string file=link.Download("/work/test.bin",local,token);
                Ok(new FileInfo(file).Length==262144,"download");
                Reject(()=>link.Download("/work/test.bin",local,token),"no overwrite");
                Ok(link.Upload(file,"/work",token)==Link.Transfer.Identical,"unchanged skip");
                File.AppendAllText(file,"new");
                Ok(link.Upload(file,"/work",token)==Link.Transfer.Conflict,"no overwrite conflict");
                var change=link.CompareOne(file,"/work",token);
                File.AppendAllText(file,"changed again");
                Reject(()=>link.UpdateOne(change,token),"stale local revision");
                var reviewed=link.CompareOne(file,"/work",token);
                link.UpdateOne(reviewed,token);
                Ok(link.CompareOne(file,"/work",token).Previous.Hash==reviewed.Hash,"reviewed binary update");
                Reject(()=>link.UpdateOne(reviewed,token),"stale remote revision");
                string up=Path.Combine(local,"上传 test.txt");File.WriteAllText(up,"upload");
                Ok(link.Upload(up,"/work",token)==Link.Transfer.Added,"verified new upload");
                Ok(link.ReadText("/work/上传 test.txt",token).Text=="upload","UTF-8 path");
                var folder=Directory.CreateDirectory(Path.Combine(local,"build")).FullName;
                File.WriteAllText(Path.Combine(folder,"sample.txt"),"nested");
                link.UploadBatch(new[]{folder},"/work",token,_=>{});
                Ok(link.ReadText("/work/build/sample.txt",token).Text=="nested","recursive incremental upload");
                var cancelFile=Path.Combine(local,"cancel.bin");File.WriteAllBytes(cancelFile,new byte[380000]);
                using(var cts=new CancellationTokenSource()){
                    Reject(()=>link.Upload(cancelFile,"/work",cts.Token,n=>cts.Cancel()),"mid-upload cancellation");
                    Ok(!link.Files.Exists("/work/cancel.bin"),"cancel cleanup");
                }
                var rev=link.ReadText("/work/example.txt",token);Ok(rev.Text=="Hello 世界\n","edit read");
                link.SaveText(rev,"updated\n",token);
                Reject(()=>link.SaveText(rev,"stale",token),"stale revision");
                Ok(link.ReadText(rev.Path,token).Text=="updated\n","preserve changed file");
                Console.WriteLine("SFTP transfer, incremental, cancellation and edit tests OK");
                for(int i=0;i<10;i++){
                    Ok(link.List("/work",token).Count>=4,"repeat list");
                    Ok(link.Upload(up,"/work",token)==Link.Transfer.Identical,"repeat upload");
                }
                var build=link.Execute("/work","make -j4",token);
                Ok(build.Status==0 && build.Text.Contains("cd '/work'")&&build.Text.Contains("make -j4"),"build scope");
                Ok(link.Execute("/work","fail-test",token).Status==17,"exit status");
                Ok(link.Execute("/work",Link.MonitorScript,token).Text.Contains("RAM"),"monitor channel");
                Ok(link.Execute("/work","large-test",token).Text.Length<265000,"bounded output");
                using(var cts=new CancellationTokenSource(200))Reject(()=>link.Execute("/work","long-test",cts.Token),"cancel");
                Reject(()=>link.Execute("/work","long-test",token,1),"command deadline");
                Console.WriteLine("Command, timeout, error, monitoring and bounded output OK");
                using(var form=Ui.Window("Arke WebView smoke",740,450)){
                    var term=new Terminal(link){Dock=DockStyle.Fill};
                    form.Controls.Add(term);string hint=null;term.DirectoryHint+=v=>hint=v;term.Failure+=v=>Console.WriteLine(v);
                    form.ShowInTaskbar=false;form.StartPosition=FormStartPosition.Manual;form.Location=new Point(-6000,-6000);form.Show();
                    _=term.Start();Pump(()=>term.Ready,18000);
                    link.Send("signal\n");Pump(()=>hint=="/work");
                    form.Close();
                }
                Console.WriteLine("Real WebView2, xterm JS and OSC 7 roundtrip OK");
                link.Send("bye\n");Pump(()=>!link.Live);
            }
            using(var form=Ui.Window("Arke   /   远程工作台",1260,780)){
                var tabs=new TabControl{Dock=DockStyle.Fill};form.Controls.Add(tabs);
                var a=new Desk(p,local);var b=new Desk(p,local,true){DockNotify=_=>{}};tabs.TabPages.Add(a);tabs.TabPages.Add(b);
                form.ShowInTaskbar=false;form.Location=new Point(-6000,-6000);form.StartPosition=FormStartPosition.Manual;form.Show();
                Console.WriteLine("Context A "+SynchronizationContext.Current);a.Start(pass,"");Pump(()=>a.Loaded,24000);
                a.Signal();Pump(()=>a.Followed);
                tabs.SelectedTab=b;Console.WriteLine("Context B "+SynchronizationContext.Current);b.Start(pass,"");try{Pump(()=>b.Loaded,20000);}finally{Console.WriteLine("UI B: "+b.StateInfo+" A: "+a.StateInfo);}
                Ok(a.Active && b.Active,"concurrent UI sessions");
                Ok((bool)DockExport.Dispatch(b,"Matches",new object[]{p.Host,p.Port,p.User}),"match identity");
                Ok(!(bool)DockExport.Dispatch(b,"Matches",new object[]{p.Host,p.Port,"other"}),"different account");
                DockExport.Dispatch(b,"Style",new object[]{true,16,false});
                DockExport.Dispatch(b,"Select",new object[]{"tools",p.Folder,1});
                b.Size=new Size(475,360);
                Application.DoEvents();
                DockExport.Dispatch(b,"Select",new object[]{"terminal",p.Folder,1});
                Render(form,"workspace");
                Ok(!a.SampleNow(),"hidden tab must not sample resources");
                Ok(b.SampleNow(),"foreground monitor starts sampling");
                Pump(()=>b.Sampled);
                Console.WriteLine("Foreground refresh and background pause OK");
                a.End();Ok(!a.Active&&b.Active,"independent close");
                b.End();form.Close();
            }
            Console.WriteLine("Two live session tabs and path sync: OK");
            using(var key=new Link(p)){
                key.Connect("",Path.Combine(root,"temporary.key"),_=>false,token);
                Ok(key.Live,"key auth and reconnect");
                WritePolicy("mode=offline\ntools=remote");Reject(()=>key.List("/",token),"policy changed");
                WritePolicy("mode=manual\ntools=remote");
                key.Send("drop\n");Pump(()=>!key.Live);
                Reject(()=>key.Send("unavailable"),"disconnected terminal input");
                Console.WriteLine("Abrupt loopback disconnect OK");
            }
            WritePolicy("mode=manual\ntools=remote");
            Book.Open(b=>b.Pins[p.Endpoint]="other");
            using(var changed=new Link(p))Reject(()=>changed.Connect(pass,"",_=>true,token),"changed pin blocked");
            Console.WriteLine(checks+" remote checks passed");
            return 0;
        }catch(Exception e){Console.Error.WriteLine(e);return 1;}
    }
}
internal sealed partial class Desk {
    internal string StateInfo=>status.Text+" visible="+Visible+" up="+up+" active="+Active+" items="+there.Items.Count+" busy="+busy+" ready="+consolePage.Controls.OfType<Terminal>().Any(t=>t.Ready);
    internal bool Loaded=>up && !busy && there.Items.Count>0 && consolePage.Controls.OfType<Terminal>().Any(x=>x.Ready);
    internal bool Followed=>remote=="/work" && !busy && there.Items.Count>=2;
    internal bool SampleNow(){
        lower.SelectedTab=monitorPage;autoRefresh.Checked=true;Poll();return nextMonitor>DateTime.UtcNow;
    }
    internal bool Sampled=>!busy&&resourceOut.Text.Contains("RAM");
    internal void Signal(){remote="/";follow.Checked=true;link.Send("signal\n");}
}
