using System;
using System.IO;
using System.Linq;
using System.Text;
using System.Collections.Generic;
using System.Net;
using System.Security.Cryptography;
using System.Text.RegularExpressions;
using System.Threading;
using System.Web.Script.Serialization;

internal static class Gate {
    internal static readonly string Root=Directory.GetParent(Path.GetDirectoryName(typeof(Gate).Assembly.Location)).FullName;
    internal static readonly string Data=Directory.Exists(Path.Combine(Root,"data")) ? Path.Combine(Root,"data","remote") :
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),"Arke-YSJ","Remote");
    internal static bool Allowed(){
#if MANUAL
        try {
            var lines=File.ReadAllLines(Path.Combine(Root,"network.ini"));
            return lines.Single(l=>l.StartsWith("mode=",StringComparison.Ordinal))=="mode=manual"
                && lines.Single(l=>l.StartsWith("tools=",StringComparison.Ordinal)).Substring(6).Split(',').Contains("remote");
        }catch(Exception){return false;}
#else
        return false;
#endif
    }
    internal static void Demand(){Require(Allowed(),"远程工作台已关闭或当前网络模式不允许连接。");}
    internal static void Require(bool ok,string error){if(!ok)throw new InvalidOperationException(error);}
    internal static string Local(string value,bool folder=true){
        Require(value!=null && Regex.IsMatch(value,@"\A[A-Za-z]:[\\/]") && value.IndexOf(':',2)<0,"请指定本地绝对路径。");
        var full=Path.GetFullPath(value);var p=Path.GetPathRoot(full);
        var type=new DriveInfo(p).DriveType;
        Require(type==DriveType.Fixed || type==DriveType.Removable || type==DriveType.Ram,"请选择本地磁盘。");
        foreach(string part in full.Substring(p.Length).Split(new[]{'\\'},StringSplitOptions.RemoveEmptyEntries)){
            p=Path.Combine(p,part);
            Require((File.GetAttributes(p)&(FileAttributes.ReparsePoint|FileAttributes.Offline))==0,"不跟随链接和占位文件。");
        }
        Require(folder?Directory.Exists(p):File.Exists(p),"文件或目录不存在。");
        return p;
    }
    internal static bool Plain(string value,int max) => !String.IsNullOrWhiteSpace(value) && value.Length<=max &&
        !value.Any(c=>Char.IsControl(c) || Char.GetUnicodeCategory(c)==System.Globalization.UnicodeCategory.Format);
    internal static string Dir(string path){
        Require(Plain(path,3072) && path.StartsWith("/",StringComparison.Ordinal),"需要有效的远端绝对路径。");
        var list=new List<string>();
        foreach(var part in path.Split('/')){
            if(part=="" || part==".")continue;
            Require(part!=".." && !part.Contains("\\"),"路径包含上级引用或反斜杠。");
            list.Add(part);
        }
        return "/"+String.Join("/",list);
    }
    internal static string Join(string dir,string leaf){
        Require(Plain(leaf,255) && leaf!="." && leaf!=".." && leaf.IndexOfAny(new[]{'/','\\'})<0,"不支持此文件名。");
        return Dir(dir.TrimEnd('/')+"/"+leaf);
    }
    internal static string SafeLeaf(string leaf){
        Join("/",leaf);
        Require(leaf.IndexOfAny(Path.GetInvalidFileNameChars())<0 && leaf.TrimEnd(' ','.')==leaf
            && !Regex.IsMatch(leaf,@"\A(?:CON|AUX|NUL|PRN|CONIN\$|CONOUT\$|COM[0-9¹²³]|LPT[0-9¹²³]) *(?:\.|$)",RegexOptions.IgnoreCase|RegexOptions.CultureInvariant),
            "此远程名称不能安全保存到 Windows。");
        return leaf;
    }
    internal static string QuoteDir(string path) => "'"+Dir(path).Replace("'","'\\''")+"'";
    internal static string Cd(string path) => "cd "+QuoteDir(path);
    internal static bool Keepable(string text) => Plain(text,1024) && !Regex.IsMatch(text,
        @"pass(word|wd|phrase)?|token|secret|credential|authorization|bearer|cookie|api[-_]?key|private[-_]?key|access[-_]?key|://\S+@|(?:^|\s)(?:-p|-u|--auth)|\b(?:gh[pousr]_|sk-|AKIA)\S+|密码|密钥",
        RegexOptions.IgnoreCase|RegexOptions.CultureInvariant,TimeSpan.FromMilliseconds(80));
}

internal sealed class Profile {
    public string Name {get;set;}="";
    public string Host {get;set;}="";
    public string User {get;set;}="";
    public int Port {get;set;}=22;
    public string Folder {get;set;}="";
    internal string Endpoint=>"["+Host.ToLowerInvariant()+"]:"+Port;
    internal string Account=>User+"@"+Endpoint;
    public override string ToString()=>Name+"   ·   "+Account;
    internal Profile Valid(){
        Host=Host.Trim().Trim('[',']');User=User.Trim();
        Gate.Require(Gate.Plain(Host,253) && (IPAddress.TryParse(Host,out _) || Uri.CheckHostName(Host)==UriHostNameType.Dns)
            && !Host.Contains("%") && Port>0 && Port<65536 && Gate.Plain(User,100) && !User.Contains("@"),"请核对服务器、端口和用户名。");
        if(String.IsNullOrWhiteSpace(Name))Name=Host;
        Gate.Require(Gate.Plain(Name,253),"别名无效。");
        if(!String.IsNullOrEmpty(Folder))Folder=Gate.Dir(Folder);
        return this;
    }
}
internal sealed class HistoryItem {
    public string Account {get;set;}
    public string Folder {get;set;}
    public string Text {get;set;}
    public long Time {get;set;}
}
internal sealed class Book {
    public List<Profile> Profiles {get;set;}=new List<Profile>();
    public Dictionary<string,string> Pins {get;set;}=new Dictionary<string,string>();
    public List<HistoryItem> History {get;set;}=new List<HistoryItem>();
    internal static string FileName=>Path.Combine(Gate.Data,"book.dat");
    internal static Book Open(Action<Book> update=null){
        using(var gate=new Mutex(false,@"Local\ArkeRemoteBook3")){
            try{Gate.Require(gate.WaitOne(3000),"保存繁忙，请重试。");}catch(AbandonedMutexException){}
            try{
                var json=new JavaScriptSerializer{MaxJsonLength=4194304,RecursionLimit=12};
                Book book=new Book();
                if(File.Exists(FileName)){
                    Gate.Require(new FileInfo(FileName).Length<=4500000,"配置文件过大。");
                    var plain=ProtectedData.Unprotect(File.ReadAllBytes(FileName),null,DataProtectionScope.CurrentUser);
                    book=json.Deserialize<Book>(Encoding.UTF8.GetString(plain));
                }
                if(update==null)return book;
                update(book);
                Gate.Require(book.Profiles.Count<=200 && book.Pins.Count<=500,"已达收藏或指纹数量上限。");
                string tmp=FileName+"."+Guid.NewGuid().ToString("N");
                Directory.CreateDirectory(Gate.Data);
                var bytes=Encoding.UTF8.GetBytes(json.Serialize(book));
                Gate.Require(bytes.Length<=4000000,"配置已满，请先清理历史。");
                try{
                    File.WriteAllBytes(tmp,ProtectedData.Protect(bytes,null,DataProtectionScope.CurrentUser));
                    if(File.Exists(FileName))File.Replace(tmp,FileName,null);else File.Move(tmp,FileName);
                }finally{if(File.Exists(tmp))File.Delete(tmp);}
                return book;
            }finally{gate.ReleaseMutex();}
        }
    }
    internal static bool Verify(Profile p,string fingerprint,Func<string,bool> ask){
        string key=p.Endpoint;
        if(Open().Pins.TryGetValue(key,out var known))return String.Equals(known,fingerprint,StringComparison.Ordinal);
        if(!ask(fingerprint))return false;
        return Open(b=>{if(!b.Pins.ContainsKey(key))b.Pins.Add(key,fingerprint);}).Pins[key]==fingerprint;
    }
    internal static bool Remember(Profile p,string folder,string text){
        if(!Gate.Keepable(text))return false;
        Open(b=>{
            b.History.RemoveAll(h=>h.Account==p.Account && h.Folder==folder && h.Text==text);
            b.History.Insert(0,new HistoryItem{Account=p.Account,Folder=folder,Text=text,Time=DateTime.UtcNow.Ticks});
            if(b.History.Count>400)b.History.RemoveRange(400,b.History.Count-400);
        });return true;
    }
}
