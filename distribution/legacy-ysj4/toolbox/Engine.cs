using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

internal sealed partial class Tools : Form {
    internal static readonly string Base=AppDomain.CurrentDomain.BaseDirectory;
    internal static readonly string Config=Path.Combine(Base,"network.ini");
    internal static readonly string Data=Directory.Exists(Path.Combine(Base,"data")) ? Path.Combine(Base,"data","tools") :
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Arke-YSJ","Tools");
    internal static readonly StringComparer Paths=StringComparer.OrdinalIgnoreCase;
    internal static string Read(string key) {
        if(!File.Exists(Config))return "";
        foreach(string line in File.ReadLines(Config))
            if(line.StartsWith(key+"=",StringComparison.Ordinal))return line.Substring(key.Length+1);
        return "";
    }
    internal static bool Manual {get{return Build.Max==2 && Read("mode")=="manual";}}
    internal static bool IsEnabled(string key) {
        return Catalog.Enabled(Read("tools")).Contains(key) && (key!="ssh" && key!="external" && key!="remote" || Manual);
    }
    internal static bool History {get{return IsEnabled("commands") && Read("history")=="1";}}
    internal static void Check(bool condition,string message) {
        if(!condition)throw new InvalidOperationException(message);
    }
    // Do not probe a share to decide whether a path is local. Also reject junctions,
    // cloud placeholders and mounted directories, including those above the target.
    internal static string Local(string value) {
        Check(!String.IsNullOrWhiteSpace(value) && value.Length>=3 && Char.IsLetter(value[0]) &&
            value[1]==':' && (value[2]=='\\'||value[2]=='/') && value.IndexOf(':',2)<0,"请选择本机磁盘中的绝对路径。");
        string p=Path.GetFullPath(value);
        string root=Path.GetPathRoot(p);
        DriveType type=new DriveInfo(root).DriveType;
        Check(type==DriveType.Fixed || type==DriveType.Removable || type==DriveType.Ram,"仅支持本地磁盘和可移动磁盘。");
        string step=root;
        foreach(string part in p.Substring(root.Length).Split(new[]{'\\'},StringSplitOptions.RemoveEmptyEntries)){
            step=Path.Combine(step,part);
            Check((File.GetAttributes(step)&(FileAttributes.ReparsePoint|FileAttributes.Offline))==0,"已跳过链接、云占位符或挂载点。");
        }
        return step;
    }
    internal static string Folder(string path) {
        var p=Local(path);
        Check(Directory.Exists(p),"请选择本机文件夹。");
        return p;
    }
    internal static bool Inside(string root,string path) {
        return Paths.Equals(root,path) || path.StartsWith(root.TrimEnd('\\')+"\\",StringComparison.OrdinalIgnoreCase);
    }
    internal static string Project(string dir) {
        foreach(var parent in Ancestors(dir))
            if(new[]{".git",".svn","SConstruct","CMakeLists.txt","Cargo.toml","pyproject.toml","package.json","go.mod"}.Any(n=>
                Directory.Exists(Path.Combine(parent,n))||File.Exists(Path.Combine(parent,n))))return parent;
        return dir;
    }
    internal static IEnumerable<string> Ancestors(string dir) {
        for(var it=new DirectoryInfo(dir);it!=null;it=it.Parent)yield return it.FullName;
    }
    internal static string Repo(string dir,string marker) {
        return Ancestors(dir).FirstOrDefault(p=>File.Exists(Path.Combine(p,marker))||Directory.Exists(Path.Combine(p,marker)));
    }
    internal static string Quote(string s) {
        Check(!s.Contains("\0"),"无效参数");
        var b=new StringBuilder("\"");int count=0;
        foreach(char ch in s) {
            if(ch=='\\'){count++;continue;}
            if(ch=='"')b.Append('\\',count*2+1);
            else b.Append('\\',count);
            b.Append(ch);count=0;
        }
        return b.Append('\\',count*2).Append('"').ToString();
    }
    internal static string FindExe(string name) {
        var candidates=new List<string>();
        if(name=="Everything.exe") {
            foreach(string key in new[]{@"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Everything",@"HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Everything"}) {
                string folder=Registry.GetValue(key,"InstallLocation",null) as string;
                if(!String.IsNullOrWhiteSpace(folder))candidates.Add(Path.Combine(folder,name));
            }
            foreach(var proc in Process.GetProcessesByName("Everything"))using(proc)try{candidates.Add(proc.MainModule.FileName);}catch{}
            candidates.Add(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"Everything",name));
        }
        foreach(string path in (Environment.GetEnvironmentVariable("PATH")??"").Split(';')){
            string location=path.Trim().Trim('"');
            if(location.Length<3 || location[1]!=':' || location[2]!='\\')continue;
            candidates.Add(Path.Combine(location,name));
            if(name=="rg.exe" && location.TrimEnd('\\').EndsWith(@"Microsoft VS Code\bin",StringComparison.OrdinalIgnoreCase)){
                try{
                    string root=Folder(Path.GetDirectoryName(location.TrimEnd('\\')));
                    foreach(var version in Directory.EnumerateDirectories(root).Take(30).Concat(new[]{root})){
                        var modules=Path.Combine(version,@"resources\app\node_modules.asar.unpacked\@vscode");
                        candidates.Add(Path.Combine(modules,@"ripgrep-universal\bin\win32-x64\rg.exe"));
                        candidates.Add(Path.Combine(modules,@"ripgrep\bin\rg.exe"));
                    }
                }catch(Exception){}
            }
        }
        foreach(string file in candidates){
            try{
                if(file.Length<3 || file[1]!=':' || new DriveInfo(file.Substring(0,3)).DriveType==DriveType.Network)continue;
                if(File.Exists(file) && Paths.Equals(Path.GetFileName(file),name))return Local(file);
            }catch(Exception){}
        }
        return null;
    }
    internal static string NeedExe(string name) {
        string file=FindExe(name);
        Check(file!=null,"未找到 "+name+"，请先安装或加入 PATH。");
        return file;
    }
    internal static void Launch(string exe,string args,string cwd) {
        using(Process.Start(new ProcessStartInfo(Local(exe),args){WorkingDirectory=Folder(cwd),UseShellExecute=false})){}
    }
    internal static void ThirdParty() { Check(Manual,"请先在 Arke 中选择手动联网模式。外部应用可自行访问网络。"); }
    // Capture output in fixed-size blocks. Stop draining into memory at the cap,
    // but continue reading the pipe so a verbose program cannot block on writes.
    static string Drain(StreamReader reader) {
        var text=new StringBuilder();
        var buffer=new char[4096];
        int n;
        while((n=reader.Read(buffer,0,buffer.Length))>0) {
            int keep=Math.Min(n,512*1024-text.Length);
            if(keep>0)text.Append(buffer,0,keep);
            if(keep<n && text.Length==512*1024)text.Append("\r\n… 输出已截断");
        }
        return text.ToString();
    }
    internal sealed class Output {public int Code;public string Text,Error;}
    internal static Output Run(string file,string args,string cwd,CancellationToken token,int seconds) {
        ThirdParty();
        var info=new ProcessStartInfo(Local(file),args){WorkingDirectory=Folder(cwd),UseShellExecute=false,CreateNoWindow=true,
            RedirectStandardOutput=true,RedirectStandardError=true,RedirectStandardInput=true,
            StandardOutputEncoding=Encoding.UTF8,StandardErrorEncoding=Encoding.UTF8};
        if(Paths.Equals(Path.GetFileName(file),"git.exe")) {
            info.EnvironmentVariables["GIT_OPTIONAL_LOCKS"]="0";
            info.EnvironmentVariables["GIT_TERMINAL_PROMPT"]="0";
            info.EnvironmentVariables["GIT_NO_LAZY_FETCH"]="1";
        }
        token.ThrowIfCancellationRequested();
        using(var p=Process.Start(info)) {
            p.StandardInput.Close();
            var a=Task.Run(()=>Drain(p.StandardOutput));
            var b=Task.Run(()=>Drain(p.StandardError));
            var watch=Stopwatch.StartNew();
            while(!p.WaitForExit(100)){
                if(token.IsCancellationRequested || watch.Elapsed.TotalSeconds>seconds){
                    try{p.Kill();}catch(InvalidOperationException){}
                    token.ThrowIfCancellationRequested();
                    throw new TimeoutException("外部程序超时。");
                }
            }
            Check(Task.WaitAll(new Task[]{a,b},3000),"输出管道仍在使用。");
            return new Output{Code=p.ExitCode,Text=a.Result,Error=b.Result};
        }
    }
    internal sealed class Row {
        internal string A,B,Path;
        internal object Tag;
        internal Row(string a,string b,string path=null,object tag=null){A=a;B=b;Path=path;Tag=tag;}
    }
    internal sealed class Report {
        internal string Info="",Details="";
        internal List<Row> Rows=new List<Row>();
        internal Report(string info){Info=info;}
        internal void Add(string a,string b,string path=null,object tag=null){if(Rows.Count<1500)Rows.Add(new Row(a,b,path,tag));}
    }
    [STAThread]
    static int Main(string[] args) {
        bool record=args.Length>0 && args[0]=="--record";
        try{
            if(record) {
                if(args.Length!=2 || !History)return 0;
                using(var reader=new StreamReader(Console.OpenStandardInput(),Encoding.UTF8)){
                    var buf=new char[2049];
                    int len=reader.ReadBlock(buf,0,buf.Length);
                    if(len>0 && len<buf.Length)Remember(Folder(args[1]),new string(buf,0,len),"地址栏","已启动");
                }
                return 0;
            }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            Application.ThreadException+=(s,e)=>MessageBox.Show(e.Exception.Message,"Arke 工具箱");
            Check(args.Length>=2 && (args[0]=="--open"||args[0]=="--history"),"请在 Arke 的本地目录中按 Ctrl+Shift+J。");
            string dir=Folder(args[1]);
            string[] selected=args.Skip(2).Take(32).Select(Local).ToArray();
            using(var tools=new Tools(dir,selected,args[0]=="--history"))Application.Run(tools);
            return 0;
        }catch(Exception e){if(!record)MessageBox.Show(e.Message,"Arke 工具箱");return 1;}
    }
}
