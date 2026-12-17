using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using System.Drawing;
using System.Windows.Forms;
using System.Text;

internal sealed partial class Tools {
    static int checks;
    static void Test(bool condition,string test){
        checks++;if(!condition)throw new Exception("Failed: "+test);
    }
    static void Reject(Action fn,string test) {
        bool failed=false;
        try{fn();}catch(Exception){failed=true;}
        Test(failed,test);
    }
    static void SetMode(string mode,bool save){
        File.WriteAllText(Config,"mode="+mode+"\n"+Catalog.Options(String.Join(",",Catalog.Keys),save));
    }
    static string Example(string root,string name,string text){
        string path=Path.Combine(root,name);
        File.WriteAllText(path,text,new UTF8Encoding(false));return path;
    }
    internal static void RunTests(string repo,string images){
        var token=CancellationToken.None;
        var stopped=new CancellationToken(true);
        var root=Directory.CreateDirectory(Path.Combine(Base,"中文 scope & space")).FullName;
        string sub=Directory.CreateDirectory(Path.Combine(root,"build")).FullName;
        string src=Example(root,"one & 零.txt","123456789");
        string second=Example(sub,"second.txt","123456789");
        string third=Example(sub,"third.txt","12345678");
        string dest=Directory.CreateDirectory(Path.Combine(Base,"target")).FullName;
        string marker=Example(root,"SConstruct","");
        SetMode("offline",false);
        Test(!Manual&&!IsEnabled("external")&&!IsEnabled("ssh")&&!History,"offline controls");
        Test(!Remember(root,"git status","地址栏","OK")&&!File.Exists(StorePath),"history opt-in");
        Reject(()=>SshArguments("sample","22",false),"offline SSH");
        Reject(()=>Command(root,"echo ok",token),"offline command");
        Reject(()=>Local(@"\\invalid.example\path"),"UNC");
        Reject(()=>Local(@"C:\x:y"),"ADS");
        Reject(()=>Local("x"),"relative");
        Test(Paths.Equals(Local(root+"\\"),root) && Inside(root,src)&&!Inside(root,root+"z"),"scope boundary");
        Test(Project(sub)==root && Identify(sub).Rows.Any(x=>x.Path==marker),"project");
        Test(Search(root,"TXT",false,token).Rows.Count==3,"filename");
        Test(Grep(root,"456789",token).Rows.Count==2,"offline contents");
        Reject(()=>Search(root,"x",false,stopped),"search cancellation");
        Test(Analyze(root,0,token).Rows.Count==3,"sizes");
        Test(Analyze(root,1,token).Rows.Count==4,"large");
        Test(Analyze(root,2,token).Rows.Count==2,"duplicates");
        Test(Analyze(root,3,token).Rows.Count==1,"artifacts");
        Test(Digest(src,"CRC32",token)=="CBF43926","crc");
        Test(Digest(src,"SHA256",token)=="15E2B0D3C33891EBB0F1EF609EC419420C20E320CE94C65FBC8C3312448EB225","sha");
        Test(Digest(src,"MD5",token)=="25F9E794323B453885F5181F1B624D0B","md5");
        Test(Digest(src,"SHA512",token).Length==128,"sha512");
        Test(FirstDifference(src,second,token)==-1 && FirstDifference(src,third,token)==8,"compare");
        Reject(()=>Digest(src,"SHA256",stopped),"hash cancellation");
        using(var stream=File.Open(src,FileMode.Open,FileAccess.Read,FileShare.None)) {
            Reject(()=>Digest(src,"SHA256",token),"locked file");
            var locked=Locks(new[]{src});
            Console.WriteLine("Restart Manager holders: "+locked.Rows.Count);
            Test(locked.Rows.Any(x=>x.A.EndsWith(System.Diagnostics.Process.GetCurrentProcess().Id.ToString())),"Restart Manager PID");
        }
        Example(Directory.CreateDirectory(Path.Combine(root,".git")).FullName,"config","metadata");
        var plan=new List<CopyItem>();
        Reject(()=>Plan(root,sub,token,plan),"overlap");
        var preview=Plan(root,dest,token,plan);
        Test(plan.Count==4 && !plan.Any(x=>x.Relative.Contains(".git")) && !Directory.EnumerateFileSystemEntries(dest).Any(),"preview read-only");
        string keep=Example(dest,Path.GetFileName(src),"do not overwrite");
        File.AppendAllText(third,"changed");
        var applied=ApplyPlan(root,dest,plan,token);
        Test(applied.Rows.Count(x=>x.A=="已复制")==2,"skip changed");
        Test(File.ReadAllText(keep)=="do not overwrite"&&!File.Exists(Path.Combine(dest,"build","third.txt")),"no overwrite");
        Test(File.ReadAllText(Path.Combine(dest,"build","second.txt"))=="123456789","copied");
        Test(!Directory.EnumerateFiles(dest,"*.tmp",SearchOption.AllDirectories).Any(),"no temp");
        Reject(()=>ApplyPlan(root,dest,plan,stopped),"sync cancellation");
        Test(Preview(src,0,token).Details=="123456789" && Preview(src,1,token).Details.Contains("31 32 33"),"preview");
        var hex=Example(root,"firmware.hex",":020000040800F2\n:0400000001020304F2\n:00000001FF\n");
        Test(Preview(hex,0,token).Details.Contains("08000003"),"HEX address");
        Example(root,"firmware.hex",":0400000001020304F3\n:00000001FF");
        Reject(()=>IntelHex(hex,token),"HEX checksum");
        Example(root,"firmware.hex",":0400000001020304F2");
        Reject(()=>IntelHex(hex,token),"HEX EOF");
        var elf=new byte[64];elf[0]=127;elf[1]=69;elf[2]=76;elf[3]=70;elf[4]=1;elf[5]=1;elf[18]=40;elf[27]=8;
        Test(Elf(elf).Contains("ARM")&&Elf(elf).Contains("8000000"),"arm");
        elf[4]=2;elf[5]=2;elf[18]=0;elf[19]=183;Test(Elf(elf).Contains("AArch64"),"ELF64 MSB");
        for(int n=0;n<64;n++){int size=n;Reject(()=>Elf(elf.Take(size).ToArray()),"ELF truncation");}
        var random=new Random(42);
        for(int i=0;i<300;i++){
            byte[] input=new byte[random.Next(0,1024)];random.NextBytes(input);
            try{Elf(input);}catch(InvalidOperationException){}
            Test(HexDump(input).Length<6000,"random bytes");
        }
        string big=Path.Combine(root,"large.bin");
        using(var stream=File.OpenWrite(big))stream.SetLength(32*1024*1024);
        Test(Preview(big,0,token).Details.Length<50000,"large preview");
        SetMode("intranet",true);
        Reject(()=>SshArguments("127.0.0.1","22",true),"intranet SSH restrictions");
        Test(History && !IsEnabled("external"),"intranet");
        foreach(string line in new[]{"--password secret","tool -p 1","curl -H Authorization:abc","token=abc","git https://a:b@localhost","echo x\necho y","x --api-key abc","echo sk-123","echo 密码"})
            Test(!Remember(root,line,"地址栏","OK"),"sensitive input skipped");
        Test(Remember(root,"echo private-value","地址栏","已启动")&&Remember(root,"echo private-value","地址栏","已启动"),"saved");
        Remember(sub,"git status","PowerShell","0");
        Remember(dest,"echo other","PowerShell","0");
        var history=Records();
        Test(Commands(history,root,0,"").Single().Count==2 && Commands(history,root,1,"").Count()==2 && Commands(history,root,2,"").Count()==3,"scopes and merge");
        Records(list=>list.First().Pin=true);
        Test(Commands(Records(),sub,3,"private").Count()==1,"pinned search");
        Test(!Encoding.UTF8.GetString(File.ReadAllBytes(StorePath)).Contains("private-value"),"encrypted file");
        SetMode("manual",true);
        Test(SshArguments("user@test.example","2233",true)=="-P 2233 \"user@test.example\"","sftp formatting");
        Reject(()=>SshArguments("-oSomething","22",true),"invalid host");
        Reject(()=>SshArguments("host","0",true),"invalid port");
        Test(Template("{dir} {file}",root,new[]{src})==Quote(root)+" "+Quote(src),"literal arguments");
        Test(Quote(@"C:\")=="\"C:\\\\\"" && Quote("a\"b")=="\"a\\\"b\"","quote");
        Reject(()=>Template("{file}",root,new string[0]),"missing selection");
        Test(EverythingQuery(root,"file",false).Contains(root) && !EverythingQuery(root,"file",true).Contains(root),"Everything scope");
        Reject(()=>EverythingQuery(root,"\"",false),"Everything quotes");
        Console.WriteLine("Everything: "+(FindExe("Everything.exe")??"not found")+"  rg: "+(FindExe("rg.exe")??"fallback"));
        var grep=Grep(root,"123456789",token);
        Test(grep.Rows.Count==2,"rg results");
        Console.WriteLine("Text search: "+grep.Info);
        Test(Command(root,"Write-Output \"hello world\"",token).Text.Trim()=="hello world","quotes in PowerShell");
        var ps=Command(root,"Write-Output 'Arke 中文'; (Get-Location).Path",token);
        Test(ps.Code==0 && ps.Text.Contains("Arke 中文") && ps.Text.Contains(root),"powershell cwd "+ps.Text+" / "+ps.Error);
        Test(Command(root,"exit 7",token).Code==7,"exit status");
        var git=Vcs(repo,0,token);
        Test(git.Info.Contains("退出码 0")&&git.Details.Contains("##"),"git status");
        for(int i=0;i<250;i++){
            byte[] bad=new byte[random.Next(1,400)];random.NextBytes(bad);
            if(bad.Length>=40)Buffer.BlockCopy(BitConverter.GetBytes(1),0,bad,20,4);
            try{IndexedResults(bad,root,false);}catch(InvalidOperationException){}catch(InvalidDataException){}
            Test(true,"bounded index decoding");
        }
        if(Environment.GetEnvironmentVariable("ARKE_TEST_EVERYTHING")=="1") {
            var hits=System.Threading.Tasks.Task.Run(()=>Indexed(Path.Combine(repo,"distribution"),"Guard.cs",false,token)).GetAwaiter().GetResult();
            Test(hits.Rows.Any(x=>Paths.Equals(x.Path,Path.Combine(repo,@"distribution\Guard.cs"))),"Everything live scoped query "+hits.Info);
            Console.WriteLine("Live local Everything query: OK");
        }
        RenderTests(root,src,images);
        Console.WriteLine(checks+" toolbox checks passed");
    }
    static void RenderTests(string root,string src,string images) {
        using(var window=new Tools(root,new[]{src},false)){
            Test(window.pages.Count==10,"all components");
            window.ShowInTaskbar=false;window.StartPosition=FormStartPosition.Manual;window.Location=new Point(-5000,-5000);
            window.Show();Application.DoEvents();
            for(int i=0;i<window.pages.Count;i++){
                window.nav.SelectedIndex=i;Application.DoEvents();
                Test(window.actions.Controls.Count>0 && window.body.Height>=120,"page "+window.pages[i]+" "+window.status.Text);
                Test(!window.actions.Controls.Cast<Control>().Any(c=>c.Bounds.Right>window.actions.Width || c.Bounds.Bottom>window.actions.Height),"layout "+window.pages[i]);
                if(window.pages[i]=="commands"){
                    var input=window.actions.Controls.OfType<TextBox>().Single(x=>x.AccessibleName=="PowerShell 命令");
                    var key=typeof(Control).GetMethod("OnKeyDown",System.Reflection.BindingFlags.NonPublic|System.Reflection.BindingFlags.Instance);
                    input.Text="unfinished";
                    key.Invoke(input,new object[]{new KeyEventArgs(Keys.Up)});
                    Test(input.Text=="echo private-value","up recalls current folder");
                    key.Invoke(input,new object[]{new KeyEventArgs(Keys.Down)});
                    Test(input.Text=="unfinished","down restores draft");
                    input.Clear();
                }
                if(window.pages[i]=="commands" ||window.pages[i]=="search"){
                    using(var bitmap=new Bitmap(window.Width,window.Height)){
                        window.DrawToBitmap(bitmap,new Rectangle(Point.Empty,window.Size));
                        bitmap.Save(Path.Combine(images,window.pages[i]+".png"));
                    }
                }
            }
            window.Close();
        }
        SetMode("offline",false);
        using(var offline=new Tools(root,new string[0],true)){
            Test(offline.pages.Count==8 && offline.pages[offline.nav.SelectedIndex]=="commands","offline command page");
        }
        File.WriteAllText(Config,"tools=\nmode=manual\nhistory=1\n");
        Reject(()=>new Tools(root,new string[0],false),"all disabled");
        Test(!History,"no capture when disabled");
        SetMode("manual",true);
    }
}
static class ToolTests {
    [STAThread]
    static int Main(string[] args){
        try{
            Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
            if(args.Length==1){
                var x=Tools.Records().Single(r=>r.Text=="echo 并发");
                if(x.Count!=12)throw new Exception("Count: "+x.Count);
                Console.WriteLine("Parallel --record: OK");
            }else Tools.RunTests(args[0],args[1]);
            return 0;
        }catch(Exception e){Console.Error.WriteLine(e);return 1;}
    }
}
