using System;
using System.IO;
using System.Text;
using System.Linq;
using System.Threading;
using System.Security.Cryptography;
using System.Collections.Generic;
using Renci.SshNet.Common;
using Renci.SshNet.Sftp;

internal sealed partial class Link {
    internal sealed class Entry {
        internal string Name,Path;
        internal bool Folder;
        internal long Size;
        internal DateTime Time;
    }
    internal sealed class Revision {
        internal string Path,Hash,Text;
        internal long Size;
        internal bool Bom;
        internal short Mode;
        internal int Owner,Group;
    }
    internal const int TextLimit=2*1024*1024;
    static readonly UTF8Encoding Strict=new UTF8Encoding(false,true);
    internal static string Parent(string path){
        var dir=Gate.Dir(path);return dir.LastIndexOf('/')<=0?"/":dir.Substring(0,dir.LastIndexOf('/'));
    }
    void Ready(CancellationToken token){
        token.ThrowIfCancellationRequested();Gate.Demand();
        Gate.Require(Live,"会话已断开。");
    }
    ISftpFile Stat(string path){
        try{return Files.Get(path);}catch(SftpPathNotFoundException){return null;}
    }
    void ValidateDir(string path){
        string current="/";
        foreach(var part in Gate.Dir(path).Split(new[]{'/'},StringSplitOptions.RemoveEmptyEntries)){
            current=Gate.Join(current,part);
            var item=Stat(current);
            Gate.Require(item!=null && item.IsDirectory && !item.IsSymbolicLink,"路径不存在或包含符号链接。");
        }
    }
    internal List<Entry> List(string path,CancellationToken token){
        Ready(token);path=Gate.Dir(path);ValidateDir(path);
        var list=new List<Entry>();
        var it=Files.ListDirectoryAsync(path,token).GetAsyncEnumerator(token);
        try{
            while(it.MoveNextAsync().AsTask().GetAwaiter().GetResult()){
                token.ThrowIfCancellationRequested();
                var f=it.Current;
                if(f.Name=="."||f.Name==".."||f.IsSymbolicLink||(!f.IsDirectory&&!f.IsRegularFile))continue;
                string full;
                try{full=Gate.Join(path,f.Name);}catch(InvalidOperationException){continue;}
                list.Add(new Entry{Name=f.Name,Path=full,Size=f.Length,Folder=f.IsDirectory,Time=f.LastWriteTimeUtc});
                if(list.Count>=5000)break;
            }
        }finally{it.DisposeAsync().AsTask().GetAwaiter().GetResult();}
        return list.OrderByDescending(f=>f.Folder).ThenBy(f=>f.Name,StringComparer.OrdinalIgnoreCase).ToList();
    }
    static string CopyHash(Stream input,Stream output,long limit,CancellationToken token,Action<long> progress=null){
        using(var sha=SHA256.Create()){
            var block=new byte[65536];int n;long total=0;
            while(true){
                token.ThrowIfCancellationRequested();n=input.Read(block,0,block.Length);if(n==0)break;
                total+=n;Gate.Require(total<=limit,"文件在读取期间增长或超过大小上限。");
                sha.TransformBlock(block,0,n,block,0);output?.Write(block,0,n);progress?.Invoke(total);
            }
            sha.TransformFinalBlock(block,0,0);return Convert.ToBase64String(sha.Hash);
        }
    }
    internal string Download(string src,string local,CancellationToken token,Action<long> progress=null){
        Ready(token);src=Gate.Dir(src);ValidateDir(Parent(src));
        var item=Stat(src);Gate.Require(item!=null && item.IsRegularFile&&!item.IsSymbolicLink,"只支持下载普通文件。");
        var root=Gate.Local(local);
        string dest=Path.Combine(root,Gate.SafeLeaf(src.Substring(src.LastIndexOf('/')+1)));
        Gate.Require(!File.Exists(dest) && !Directory.Exists(dest),"本地已有同名项，已保留原文件。");
        string tmp=Path.Combine(root,".arke-"+Guid.NewGuid().ToString("N")+".part");
        bool own=false;
        try{
            using(var from=Files.OpenRead(src))
            using(var to=new FileStream(tmp,FileMode.CreateNew,FileAccess.Write,FileShare.None)){
                own=true;CopyHash(from,to,item.Length,token,progress);
                Gate.Require(to.Length==item.Length,"下载长度不一致。");
            }
            Ready(token);Gate.Local(root);
            var after=Stat(src);
            Gate.Require(after!=null && after.Length==item.Length && after.LastWriteTimeUtc==item.LastWriteTimeUtc,"远端内容已变化，请重新下载。");
            File.Move(tmp,dest);own=false;return dest;
        }finally{if(own)File.Delete(tmp);}
    }
    static short Mode(ISftpFile f){
        var a=f.Attributes;
        return (short)((a.OwnerCanRead?256:0)|(a.OwnerCanWrite?128:0)|(a.OwnerCanExecute?64:0)|
            (a.GroupCanRead?32:0)|(a.GroupCanWrite?16:0)|(a.GroupCanExecute?8:0)|
            (a.OthersCanRead?4:0)|(a.OthersCanWrite?2:0)|(a.OthersCanExecute?1:0));
    }
    internal Revision ReadText(string path,CancellationToken token)=>Snapshot(path,token,true);
    Revision Snapshot(string path,CancellationToken token,bool asText){
        Ready(token);path=Gate.Dir(path);ValidateDir(Parent(path));
        var attr=Stat(path);
        Gate.Require(attr!=null && attr.IsRegularFile && !attr.IsSymbolicLink && (!asText || attr.Length<=TextLimit),"请确认远端存在同名普通文件。文本编辑仅支持 2 MiB 内的 UTF-8 文件。");
        using(var input=Files.OpenRead(path))
        using(var data=asText?new MemoryStream():null){
            string hash=CopyHash(input,data,asText?TextLimit:attr.Length,token);
            if(!asText)return new Revision{Path=path,Hash=hash,Size=attr.Length,Mode=Mode(attr),Owner=attr.Attributes.UserId,Group=attr.Attributes.GroupId};
            var bytes=data.ToArray();bool bom=bytes.Length>=3 && bytes[0]==239 && bytes[1]==187 && bytes[2]==191;
            string text=Strict.GetString(bytes,bom?3:0,bytes.Length-(bom?3:0));
            Gate.Require(!text.Contains("\0") && bytes.LongLength==attr.Length,"文件是二进制或读取期间发生变化。");
            return new Revision{Path=path,Hash=hash,Text=text,Bom=bom,Mode=Mode(attr),Owner=attr.Attributes.UserId,Group=attr.Attributes.GroupId};
        }
    }
    internal void SaveText(Revision original,string text,CancellationToken token){
        byte[] bytes=Strict.GetBytes((original.Bom?"\uFEFF":"")+text);
        Gate.Require(bytes.Length<=TextLimit && !text.Contains("\0"),"文本超过大小限制或包含空字符。");
        using(var src=new MemoryStream(bytes))Publish(src,original.Path,original,token,null);
    }
    internal sealed class Review {
        internal Revision Previous;
        internal string Source,Hash;
        internal long Length;
    }
    internal Review CompareOne(string path,string folder,CancellationToken token){
        path=Gate.Local(path,false);
        var remote=Snapshot(Gate.Join(folder,Path.GetFileName(path)),token,false);
        using(var input=File.OpenRead(path))return new Review{
            Source=path,Length=input.Length,Hash=CopyHash(input,null,input.Length,token),Previous=remote
        };
    }
    internal void UpdateOne(Review review,CancellationToken token){
        Ready(token);
        using(var input=File.OpenRead(Gate.Local(review.Source,false))){
            Gate.Require(input.Length==review.Length && CopyHash(input,null,input.Length,token)==review.Hash,"本地文件已变化，请重新比较。");
            input.Position=0;Publish(input,review.Previous.Path,review.Previous,token,null);
        }
    }
    void Publish(Stream src,string dest,Revision original,CancellationToken token,Action<long> progress){
        Ready(token);ValidateDir(Parent(dest));
        string stage=Gate.Join(Parent(dest),".arke-"+Guid.NewGuid().ToString("N")+".part");
        bool own=false;
        try{
            string digest;
            using(var stream=Files.Open(stage,FileMode.CreateNew,FileAccess.Write)){
                own=true;Files.Get(stage).SetPermissions(600);
                digest=CopyHash(src,stream,src.Length,token,progress);
            }
            using(var check=Files.OpenRead(stage))Gate.Require(digest==CopyHash(check,null,src.Length,token),"临时文件 SHA-256 校验失败。");
            Ready(token);
            if(original==null){
                Gate.Require(Stat(dest)==null,"目标已出现同名项，不覆盖。");
                Files.RenameFile(stage,dest);
            }else{
                var now=Snapshot(dest,token,false);
                Gate.Require(now.Hash==original.Hash && now.Mode==original.Mode && now.Owner==original.Owner && now.Group==original.Group,
                    "文件内容或权限已变化。未覆盖，请重新打开并合并修改。");
                var staged=Stat(stage);
                Gate.Require(staged.Attributes.UserId==original.Owner && staged.Attributes.GroupId==original.Group,"保存会改变文件所有者或组，已拒绝。");
                // SSH.NET accepts the octal *digits*, not the mode's bit mask.
                staged.SetPermissions(short.Parse(Convert.ToString(original.Mode,8),System.Globalization.CultureInfo.InvariantCulture));
                Ready(token);
                // Requires the server's atomic POSIX rename extension. Never remove the original.
                Files.RenameFile(stage,dest,true);
            }
            own=false;
        }finally{
            if(own && Live && Gate.Allowed())try{Files.DeleteFile(stage);}catch(Exception){}
        }
    }
    internal enum Transfer { Added,Identical,Conflict }
    internal Transfer Upload(string local,string dir,CancellationToken token,Action<long> progress=null){
        Ready(token);local=Gate.Local(local,false);dir=Gate.Dir(dir);ValidateDir(dir);
        string dest=Gate.Join(dir,Path.GetFileName(local));
        using(var src=File.OpenRead(local)){
            var old=Stat(dest);
            if(old!=null){
                if(!old.IsRegularFile || old.IsSymbolicLink || old.Length!=src.Length)return Transfer.Conflict;
                using(var remote=Files.OpenRead(dest))
                    return CopyHash(src,null,src.Length,token)==CopyHash(remote,null,src.Length,token)?Transfer.Identical:Transfer.Conflict;
            }
            Publish(src,dest,null,token,progress);return Transfer.Added;
        }
    }
    static bool RegexValidLocal(string path){
        return path.Length>=3 && Char.IsLetter(path[0]) && path[1]==':' && path[2]=='\\' &&
            new DriveInfo(path.Substring(0,3)).DriveType!=DriveType.Network;
    }
    internal string UploadBatch(string[] paths,string dst,CancellationToken token,Action<string> progress){
        int added=0,skipped=0,conflicts=0,visited=0;
        var queue=new Queue<Tuple<string,string>>();
        foreach(var p in paths)queue.Enqueue(Tuple.Create(p,dst));
        while(queue.Count>0){
            Ready(token);var next=queue.Dequeue();string path=next.Item1,folder=next.Item2;
            if(++visited>5000)throw new IOException("批次超过 5000 项，已完成的文件保留。");
            Gate.Require(RegexValidLocal(path),"不允许共享路径。");
            var attrs=File.GetAttributes(path);
            if((attrs&(FileAttributes.ReparsePoint|FileAttributes.Offline|FileAttributes.System|FileAttributes.Encrypted))!=0){skipped++;continue;}
            var name=Path.GetFileName(path);
            if(new[]{".git",".svn",".ssh",".env"}.Contains(name,StringComparer.OrdinalIgnoreCase)){skipped++;continue;}
            progress(name+"   ·   "+visited);
            if(Directory.Exists(path)){
                Gate.Local(path);ValidateDir(folder);string sub=Gate.Join(folder,name);
                var existing=Stat(sub);
                if(existing==null)Files.CreateDirectory(sub);
                else if(existing.IsSymbolicLink||!existing.IsDirectory){conflicts++;continue;}
                foreach(var child in Directory.EnumerateFileSystemEntries(path)){
                    Gate.Require(visited+queue.Count<5000,"目录超过 5000 项，已停止。");
                    queue.Enqueue(Tuple.Create(child,sub));
                }
            }else{
                var result=Upload(path,folder,token,n=>progress(name+"   ·   "+n/1024+" KiB"));
                if(result==Transfer.Added)added++;else if(result==Transfer.Conflict)conflicts++;else skipped++;
            }
        }
        return "新增 "+added+" 个文件   ·   相同或排除 "+skipped+"   ·   同名冲突 "+conflicts+"（未覆盖）";
    }
}
