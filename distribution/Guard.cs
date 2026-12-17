using System;
using System.IO;
using System.Text;
using System.Threading;
using System.Diagnostics;
using System.Linq;
using System.Reflection;
using System.Net;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using System.Drawing;
using Microsoft.Win32;
using System.Collections.Generic;

internal static partial class ArkeDistribution {

#if TEST_GUARD
    static readonly string Programs=AppDomain.CurrentDomain.BaseDirectory;
#else
    static readonly string Programs=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Programs");
#endif
    static readonly string App=Path.Combine(Programs,"Arke-YSJ");
    static readonly string Rescue=Path.Combine(Programs,"Arke-YSJ-Recovery");
    static readonly string Exe=Path.Combine(App,"arke.exe");
    static readonly string Backup=Path.Combine(Rescue,"Restore.exe");
    static readonly string Guard=Path.Combine(Rescue,"arke.exe");
    static readonly string Config=Path.Combine(App,"network.ini");
    static readonly string Self=Assembly.GetExecutingAssembly().Location;
    static readonly string History=Path.Combine(Rescue,"failures.txt");
    static readonly string[] Modes={"offline","intranet","manual"};
    static readonly string[] Labels={"离线模式","内网模式","手动联网模式"};
    const string Defaults="10.0.0.0/8,172.16.0.0/12,192.168.0.0/16,fc00::/7";
    static string Quote(string value) {
        if(value.Contains("\"") || value.Contains("\0"))throw new ArgumentException("无效路径");
        int n=value.Length-value.TrimEnd('\\').Length;
        return "\""+value+new string('\\',n)+"\"";
    }
    static Process Run(string file,string args) {
        return Process.Start(new ProcessStartInfo(file,args){UseShellExecute=false,WorkingDirectory=Path.GetDirectoryName(file)});
    }
    static bool WaitFor(string file,string args,int ms) {
        using(var p=Run(file,args))return p.WaitForExit(ms) && p.ExitCode==0;
    }
    static IEnumerable<Process> Instances() {
        foreach(var p in Process.GetProcessesByName("arke")){
            bool ok=false;
            try {ok=String.Equals(p.MainModule.FileName,Exe,StringComparison.OrdinalIgnoreCase);}catch{}
            try{if(ok)yield return p;}finally{p.Dispose();}
        }
    }
    static void Atomic(string path,string contents) {
        string tmp=path+"."+Guid.NewGuid().ToString("N");
        File.WriteAllText(tmp,contents,new UTF8Encoding(false));
        if(File.Exists(path))File.Replace(tmp,path,null); else File.Move(tmp,path);
    }
    static bool Restore() {
#if TEST_GUARD
        File.AppendAllText(Path.Combine(Programs,"restore.test"),"1");return true;
#else
        if(File.Exists(Backup) && WaitFor(Backup,"--restore-explorer",10000))return true;
        return File.Exists(Exe) && WaitFor(Exe,"--restore-explorer",10000);
#endif
    }
    static void Log(string message) {
        try{File.AppendAllText(Path.Combine(Rescue,"recovery.log"),DateTime.Now.ToString("s")+" "+message+Environment.NewLine);}catch{}
    }
    static void StopGracefully() {
        if(!Instances().Any())return;
        if(!File.Exists(Exe)||!WaitFor(Exe,"--quit",25000))throw new IOException("Arke 正忙，请等待文件操作完成后退出再试。");
        for(int i=0;i<60 && Instances().Any();i++)Thread.Sleep(100);
        if(Instances().Any())throw new IOException("Arke 尚未退出。未强制结束进程。");
    }
    static bool ValidNetwork(string s) {
        string[] pair=s.Trim().Split('/');
        IPAddress ip; int n;
        return pair.Length==2 && IPAddress.TryParse(pair[0],out ip) && ip.ToString().Equals(pair[0],StringComparison.OrdinalIgnoreCase)
            && int.TryParse(pair[1],out n) && n>0 && n<=ip.GetAddressBytes().Length*8;
    }
    static bool Threshold(long now,IEnumerable<long> times){
        return times.Count(t=>t<=now && now-t<=TimeSpan.TicksPerMinute)>=3;
    }
    static bool RecoverNow(bool missing) {
        using(var mutex=new Mutex(false,@"Local\ArkeYSJRecovery")){
            try { if(!mutex.WaitOne(2000))return missing;} catch(AbandonedMutexException){}
            try{
                long now=DateTime.UtcNow.Ticks;
                var list=new List<long>();
                if(File.Exists(History))foreach(string line in File.ReadAllLines(History)){
                    long t;if(long.TryParse(line,out t) && t<=now && now-t<=TimeSpan.TicksPerMinute)list.Add(t);
                }
                list.Add(now);Atomic(History,String.Join("\n",list));
                return missing||Threshold(now,list);
            }finally{mutex.ReleaseMutex();}
        }
    }
    [DllImport("user32.dll",SetLastError=true)]
    static extern IntPtr SendMessageTimeout(IntPtr hwnd,uint msg,IntPtr w,IntPtr l,uint flags,uint ms,out IntPtr result);
    static bool Ready(Process p){
        try{
            p.Refresh();IntPtr h=p.MainWindowHandle,r;
            return h!=IntPtr.Zero && SendMessageTimeout(h,0,IntPtr.Zero,IntPtr.Zero,2,300,out r)!=IntPtr.Zero;
        }catch{return false;}
    }
    static bool Launch(string args) {
        bool warm=Instances().Any(Ready);
        var clock=Stopwatch.StartNew();
        using(var child=Run(Exe,args)){
            while(clock.ElapsedMilliseconds<(warm?2000:5000)){
                if(child.HasExited && child.ExitCode!=0)return false;
                if(Instances().Any(Ready) && (child.HasExited || Ready(child))){
                    Thread.Sleep(350);
                    if(Instances().Any(Ready))return true;
                }
                Thread.Sleep(80);
            }
        }
        return false;
    }
    static int Handle(string[] argv) {
        string arg=argv.Length==0?"--home":argv[0];
        if(argv.Length>1)return 2;
        if(arg.Equals("-Embedding",StringComparison.OrdinalIgnoreCase) || arg.Equals("/Embedding",StringComparison.OrdinalIgnoreCase)){
            if(File.Exists(Exe)){Run(Exe,"-Embedding");return 0;}
            Restore();return 1;
        }
        if(arg!="--home" && !Path.IsPathRooted(arg) && !arg.StartsWith("::{") && !arg.StartsWith("shell:",StringComparison.OrdinalIgnoreCase))return 2;
        // Do not route a request back into a launcher during fallback.
        using(var probe=new Mutex(false,@"Local\ArkeYSJExplorerFallback")){
            try{if(!probe.WaitOne(0))return 1;}catch(AbandonedMutexException){}
            probe.ReleaseMutex();
        }
        try{
            if(File.Exists(Exe) && Launch(Quote(arg))) return 0;
        }catch(Exception e){Log(e.GetType().Name);}
        Log("Arke unavailable. Falling back to Explorer.");
        try{
            if(RecoverNow(!File.Exists(Exe))){

                try{if(Directory.Exists(App))Atomic(Path.Combine(App,"integration.once"),"off");}catch(IOException ex){Log(ex.Message);}
                bool restored=Restore();
                Log(restored?"Association restored":"Restore failed");
#if !TEST_GUARD
                new Thread(delegate(){MessageBox.Show(restored?"Arke 未正常启动，已恢复原文件夹关联。":"自动恢复失败，请使用开始菜单中的恢复工具。","Arke 恢复");}).Start();
#endif
            }
        }catch(Exception e){Log(e.GetType().Name);}
#if TEST_GUARD
        File.AppendAllText(Path.Combine(Programs,"fallback.test"),"1");
#else
        // A second shell dispatch of the same fallback must not start another Explorer.
        using(var gate=new Mutex(false,@"Local\ArkeYSJExplorerFallback")){
            try {if(!gate.WaitOne(0))return 1;} catch(AbandonedMutexException){}
            try{
                Run(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows),"explorer.exe"),
                    arg=="--home"?"/separate":"/separate,/e,"+Quote(arg));
                Thread.Sleep(1500);
            }finally{gate.ReleaseMutex();}
        }
#endif
        return 1;
    }
}
