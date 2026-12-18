using System;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Collections.Concurrent;
using Microsoft.Win32.SafeHandles;

// A pseudoconsole per tab. Read, write and teardown run off the UI thread.
// No path supplied by Explorer is interpreted as executable text at startup.
internal sealed class Link : IDisposable {
    [StructLayout(LayoutKind.Sequential)]
    struct Startup {
        public int size;
        public IntPtr reserved, desktop, title;
        public int x,y,w,h,cols,rows,fill,flags;
        public short show,extra;
        public IntPtr bytes,stdin,stdout,stderr,attributes;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo {public IntPtr process,thread;public int pid,tid;}
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool CreatePipe(out SafeFileHandle r,out SafeFileHandle w,IntPtr attr,int bytes);
    [DllImport("kernel32.dll")]static extern int CreatePseudoConsole(int size,SafeFileHandle r,SafeFileHandle w,int flags,out IntPtr console);
    [DllImport("kernel32.dll")]static extern int ResizePseudoConsole(IntPtr console,int size);
    [DllImport("kernel32.dll")]static extern void ClosePseudoConsole(IntPtr console);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool InitializeProcThreadAttributeList(IntPtr list,int count,int flags,ref IntPtr bytes);
    [DllImport("kernel32.dll",SetLastError=true)]static extern bool UpdateProcThreadAttribute(IntPtr list,int flags,IntPtr key,IntPtr value,IntPtr size,IntPtr old,IntPtr ret);
    [DllImport("kernel32.dll")]static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll",CharSet=CharSet.Unicode,SetLastError=true)]
    static extern bool CreateProcessW(string exe,StringBuilder args,IntPtr ps,IntPtr ts,bool inherit,uint flags,IntPtr env,string dir,ref Startup startup,out ProcessInfo result);
    [DllImport("kernel32.dll")]static extern bool CloseHandle(IntPtr h);
    readonly object gate=new object();
    readonly BlockingCollection<byte[]> input=new BlockingCollection<byte[]>(128);
    internal readonly BlockingCollection<byte[]> Output=new BlockingCollection<byte[]>(160);
    readonly CancellationTokenSource cancel=new CancellationTokenSource();
    internal readonly string Token="p"+Guid.NewGuid().ToString("N");
    internal string Kind,Folder;
    internal volatile string Reason;
    internal bool AtPrompt;
    internal bool Live=>closing==0 && Reason==null;
    IntPtr pseudo;
    int closing;
    FileStream write,read;
    static int Size(int x,int y)=>x|(y<<16);
    static void Check(bool success){if(!success)throw new Win32Exception(Marshal.GetLastWin32Error());}

    internal static string Executable(string kind){
        string dir=Environment.SystemDirectory;
        string file=kind=="cmd"?"cmd.exe":kind=="powershell"?@"WindowsPowerShell\v1.0\powershell.exe":kind=="wsl"?"wsl.exe":throw new InvalidOperationException("未知终端类型。");
        var path=Path.Combine(dir,file);
        Tools.Check(File.Exists(path),"系统未安装 "+file);
        return path;
    }
    internal static string WslArguments(string path){
        if(path.StartsWith(@"\\wsl.localhost\",StringComparison.OrdinalIgnoreCase)||path.StartsWith(@"\\wsl$\",StringComparison.OrdinalIgnoreCase)){
            var fields=path.Split('\\');
            Tools.Check(fields.Length>=4 && System.Text.RegularExpressions.Regex.IsMatch(fields[3],@"\A[A-Za-z0-9][A-Za-z0-9._-]{0,99}\z"),"无法识别 WSL 发行版。");
            var parts=fields.Skip(4).ToArray();
            Tools.Check(!parts.Any(p=>p==".."||p.Contains("/")||p.Contains("\"")||p.Any(char.IsControl)),"WSL 路径无效。");
            return "-d "+fields[3]+" --cd "+Tools.Quote("/"+String.Join("/",parts));
        }
        return "--cd "+Tools.Quote(Tools.Folder(path));
    }
    internal string Arguments(string kind,string cwd){
        switch(kind){
            case "cmd":return "/D /Q";
            case "wsl":return WslArguments(cwd);
            case "powershell":
                // Identify a new prompt for this tab. Terminal output alone never supplies commands.
                return "-NoLogo -NoProfile -NoExit -Command \"function global:prompt { "+
                    "if ($pwd.Provider.Name -eq 'FileSystem') { [Console]::Write(([string][char]27)+']7;file://"+Token+"/'+$pwd.ProviderPath.Replace('\\','/')+[char]7) }; 'PS '+$pwd.Path+'> ' }\"";
            default:throw new InvalidOperationException("不支持的命令行。");
        }
    }
    internal void Start(string kind,string cwd){
        PanelPolicy.Demand("commands",true);
        Kind=kind;Folder=cwd;
        var exe=Executable(kind);
        string args=Arguments(kind,cwd);
        var dir=kind=="wsl"?Environment.SystemDirectory:Tools.Folder(cwd);
        SafeFileHandle a=null,b=null,c=null,d=null;
        IntPtr list=IntPtr.Zero,n=IntPtr.Zero;bool initialized=false;
        try {
            Check(CreatePipe(out a,out b,IntPtr.Zero,0));
            Check(CreatePipe(out c,out d,IntPtr.Zero,0));
            Marshal.ThrowExceptionForHR(CreatePseudoConsole(Size(100,26),a,d,0,out pseudo));
            a.Dispose();d.Dispose();
            read=new FileStream(c,FileAccess.Read,4096,false);
            write=new FileStream(b,FileAccess.Write,4096,false);
            InitializeProcThreadAttributeList(IntPtr.Zero,1,0,ref n);
            if(n==IntPtr.Zero)throw new Win32Exception();
            list=Marshal.AllocHGlobal(n);
            Check(InitializeProcThreadAttributeList(list,1,0,ref n));initialized=true;
            Check(UpdateProcThreadAttribute(list,0,new IntPtr(0x20016),pseudo,new IntPtr(IntPtr.Size),IntPtr.Zero,IntPtr.Zero));
            // Explicit null standard handles are required when the panel's own stdin and
            // stdout are redirected. Otherwise the child can inherit the supervisor pipe.
            var startup=new Startup{size=Marshal.SizeOf(typeof(Startup)),flags=0x100,attributes=list};
            PanelPolicy.Demand("commands",true);
            Check(CreateProcessW(exe,new StringBuilder(Tools.Quote(exe)+" "+args),IntPtr.Zero,IntPtr.Zero,false,0x80000,IntPtr.Zero,dir,ref startup,out var p));
            CloseHandle(p.thread);CloseHandle(p.process);
            Task.Factory.StartNew(ReadLoop,TaskCreationOptions.LongRunning);
            Task.Factory.StartNew(WriteLoop,TaskCreationOptions.LongRunning);
        }catch{
            a?.Dispose();d?.Dispose();b?.Dispose();c?.Dispose();Dispose();throw;
        }finally{
            if(initialized)DeleteProcThreadAttributeList(list);
            if(list!=IntPtr.Zero)Marshal.FreeHGlobal(list);
        }
    }
    void ReadLoop(){
        try{
            var buf=new byte[16384];
            for(;;){
                int n=read.Read(buf,0,buf.Length);
                if(n==0)break;
                if(closing!=0)continue;
                var bytes=new byte[n];Buffer.BlockCopy(buf,0,bytes,0,n);
                try{Output.Add(bytes,cancel.Token);}catch(OperationCanceledException){}
            }
        }catch(Exception e){if(closing==0)Reason=e.Message;}
        finally{Reason=Reason??"会话已结束";cancel.Cancel();read.Dispose();Dispose();}
    }
    void WriteLoop(){
        try{
            foreach(byte[] block in input.GetConsumingEnumerable(cancel.Token)){
                PanelPolicy.Demand("commands",true);
                write.Write(block,0,block.Length);write.Flush();
            }
        }catch(OperationCanceledException){}catch(Exception e){Reason=e.Message;Dispose();}
        finally{try{write.Dispose();}catch{}}
    }
    internal void Send(string text){
        // Focus reporting is terminal state, not keystrokes in the user's command line.
        if(text!="\x1b[I" && text!="\x1b[O")AtPrompt=false;
        Tools.Check(Live && text.Length<=16384 && input.TryAdd(Encoding.UTF8.GetBytes(text)),"终端已关闭或输入繁忙。");
    }
    internal void Resize(int x,int y){
        if(x<2||x>500||y<1||y>300)return;
        Task.Run(()=>{lock(gate){if(Live && pseudo!=IntPtr.Zero)ResizePseudoConsole(pseudo,Size(x,y));}});
    }
    internal string Hint(string value){
        var prefix="file://"+Token+"/";
        if(!value.StartsWith(prefix,StringComparison.Ordinal)||Kind!="powershell"||!Live)return null;
        string s=value.Substring(prefix.Length).Replace('/','\\');
        if(s.Any(char.IsControl))return null;
        try{Folder=Tools.Folder(s);AtPrompt=true;
        return Folder;}catch{return null;}
    }
    internal bool Follow(string path){
        if(!AtPrompt||!Live||Kind!="powershell"||path.Any(char.IsControl)||path.IndexOfAny(new[]{(char)0x2018,(char)0x2019,(char)0x201a,(char)0x201b})>=0)return false;
        var folder=Tools.Folder(path);
        if(Tools.Paths.Equals(folder,Folder))return true;
        Send("Set-Location -LiteralPath '"+folder.Replace("'","''")+"'\r");
        return true;
    }
    public void Dispose(){
        if(Interlocked.Exchange(ref closing,1)!=0)return;
        cancel.Cancel();
        Task.Run(()=>{lock(gate){
            if(pseudo!=IntPtr.Zero){ClosePseudoConsole(pseudo);pseudo=IntPtr.Zero;}
        }});
    }
}
