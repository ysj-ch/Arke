using System;
using System.IO;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows.Forms;

internal sealed partial class Tools {
    internal sealed class Scan {
        internal int Skipped,Seen;
        internal bool Limited;
        internal IEnumerable<FileSystemInfo> Walk(string root,CancellationToken token,bool syncing=false) {
            var pending=new Stack<string>();pending.Push(Folder(root));
            while(pending.Count>0){
                token.ThrowIfCancellationRequested();
                string path=pending.Pop();
                IEnumerator<FileSystemInfo> items=null;
                try {items=new DirectoryInfo(Folder(path)).EnumerateFileSystemInfos().GetEnumerator();}
                catch(Exception){Skipped++;}
                if(items==null)continue;
                using(items)while(true){
                    token.ThrowIfCancellationRequested();
                    if(Seen>=100000){Limited=true;yield break;}
                    FileSystemInfo item;
                    try{
                        if(!items.MoveNext())break;
                        Seen++;
                        item=items.Current;
                        if((item.Attributes&(FileAttributes.ReparsePoint|FileAttributes.Offline))!=0){Skipped++;continue;}
                        if(syncing && (Paths.Equals(item.Name,".git") || Paths.Equals(item.Name,".svn") ||
                            (item.Attributes&(FileAttributes.System|FileAttributes.Encrypted))!=0)){Skipped++;continue;}
                        if(item is DirectoryInfo)pending.Push(item.FullName);
                    }catch(IOException){Skipped++;break;}
                    catch(UnauthorizedAccessException){Skipped++;break;}
                    catch(System.Security.SecurityException){Skipped++;break;}
                    yield return item;
                }
            }
        }
        internal string Summary(){return "  ·  查看 "+Seen+" 项，跳过 "+Skipped+" 项"+(Limited?"  ·  已到扫描上限，结果不完整":"");}
    }
    internal static string FormatBytes(long n) {
        if(n<1024)return n+" B";
        string[] units={"KiB","MiB","GiB","TiB","PiB","EiB"};double v=n;
        foreach(string unit in units){v/=1024;if(v<1024)return v.ToString("0.##")+" "+unit;}
        return n+" B";
    }
    internal static byte[] Prefix(string file,int cap) {
        using(var stream=new FileStream(Local(file),FileMode.Open,FileAccess.Read,FileShare.ReadWrite|FileShare.Delete))
        using(var r=new BinaryReader(stream))return r.ReadBytes(cap);
    }
    internal static Report Search(string cwd,string term,bool contents,CancellationToken token) {
        Check(!String.IsNullOrWhiteSpace(term),"请输入关键词。");
        var report=new Report("");var scan=new Scan();
        foreach(var entry in scan.Walk(cwd,token)) {
            try{
                if(contents){
                    var file=entry as FileInfo;
                    if(file==null)continue;
                    if(file.Length>2097152){scan.Skipped++;continue;}
                    var bytes=Prefix(file.FullName,2097152);
                    if(Array.IndexOf(bytes,(byte)0)>=0)continue;
                    string text=Encoding.UTF8.GetString(bytes);
                    int hit=text.IndexOf(term,StringComparison.OrdinalIgnoreCase);if(hit<0)continue;
                    int line=1;for(int i=0;i<hit;i++)if(text[i]=='\n')line++;
                    report.Add(entry.Name+"  ·  "+line,entry.FullName,entry.FullName);
                }else if(entry.Name.IndexOf(term,StringComparison.OrdinalIgnoreCase)>=0)
                    report.Add(entry.Name,entry.FullName,entry.FullName);
            }catch(IOException){scan.Skipped++;}catch(UnauthorizedAccessException){scan.Skipped++;}catch(InvalidOperationException){scan.Skipped++;}
            if(report.Rows.Count>=1000){scan.Limited=true;break;}
        }
        report.Info="本地匹配 "+report.Rows.Count+scan.Summary();return report;
    }
    internal static Report Grep(string cwd,string term,CancellationToken token){
        Check(!String.IsNullOrWhiteSpace(term),"请输入关键词。");
        string rg=FindExe("rg.exe");
        if(rg==null || !Manual){
            var fallback=Search(cwd,term,true,token);
            fallback.Info="使用内置搜索  ·  "+fallback.Info;return fallback;
        }
        var result=Run(rg,"--no-config --no-follow --no-messages --color never --max-filesize 2M --ignore-case -l -F -e "+Quote(term)+" -- .",cwd,token,55);
        Check(result.Code==0||result.Code==1,"ripgrep 未能完成查询。"+result.Error);
        var report=new Report("");
        foreach(string line in result.Text.Split(new[]{'\r','\n'},StringSplitOptions.RemoveEmptyEntries)) {
            try{
                string file=Local(Path.Combine(cwd,line));
                if(Inside(cwd,file))report.Add(Path.GetFileName(file),file,file);
            }catch(Exception){}
        }
        report.Info="ripgrep  ·  "+report.Rows.Count+" 个文件（最多 1500 项，按忽略规则搜索）";return report;
    }
    internal static string EverythingQuery(string cwd,string term,bool all) {
        Check(term.Length>0 && term.Length<=512 && !term.Contains("\"") && !term.Any(Char.IsControl),"请输入不含双引号的关键词。");
        string search=all?term:"\""+cwd.TrimEnd('\\')+"\\\" "+term;
        return "-newwindow -search \""+search.Replace("\"","\"\"\"")+"\"";
    }
    void SearchPage(){
        help.Text="内置搜索按字面匹配。内容限 2 MiB 内的 UTF-8 文本。Everything 读取本机索引，双击结果在 Arke 定位。";
        var query=Input(250,"");
        var mode=Choice("文件名","文件内容","内容 · ripgrep","Everything · 当前","Everything · 全盘","Everything 窗口");
        if(Manual)mode.SelectedIndex=3;
        var submit=ActionButton("搜索",()=>{
            string term=query.Text.Trim();int choice=mode.SelectedIndex;
            if(choice==5){ThirdParty();Launch(NeedExe("Everything.exe"),EverythingQuery(dir,term,false),Base);status.Text="已将查询交给 Everything。";return;}
            if(choice==3 || choice==4){
                ThirdParty();
                Work(t=>{
                    try{return Indexed(dir,term,choice==4,t);}
                    catch(InvalidOperationException e){
                        if(choice==4)throw;
                        var local=Search(dir,term,false,t);
                        local.Info=e.Message+" 改用文件名搜索。"+local.Info;
                        return local;
                    }
                });
                return;
            }
            Work(t=>choice==2?Grep(dir,term,t):Search(dir,term,choice==1,t));
        },true);
        query.KeyDown+=(s,e)=>{if(e.KeyCode==Keys.Enter){e.SuppressKeyPress=true;submit.PerformClick();}};
        status.Text=Manual?"第三方搜索按需启动，未找到 rg 时使用内置内容搜索。":"当前模式仅使用内置搜索。";
    }
    internal static Report Analyze(string cwd,int kind,CancellationToken token) {
        var scan=new Scan();var report=new Report("");
        var files=new List<FileInfo>();
        var sizes=new Dictionary<string,long>(Paths);
        var build=new HashSet<string>(new[]{"target","build","dist","bin","obj",".vs","__pycache__","node_modules",".pytest_cache","out","CMakeFiles"},Paths);
        long sum=0;
        foreach(var item in scan.Walk(cwd,token)){
            var file=item as FileInfo;if(file==null)continue;
            try{
                if(kind==1 || kind==2)files.Add(file);
                sum+=file.Length;
                if(kind==0 || kind==3){
                    string group=kind==0?Path.Combine(cwd,file.FullName.Substring(cwd.TrimEnd('\\').Length+1).Split('\\')[0]):
                        Ancestors(file.DirectoryName).TakeWhile(p=>Inside(cwd,p)).FirstOrDefault(p=>build.Contains(Path.GetFileName(p)));
                    if(group!=null){
                        long old;sizes.TryGetValue(group,out old);sizes[group]=old+file.Length;
                    }
                }
            }catch(IOException){scan.Skipped++;}
        }
        if(kind==1){
            foreach(var x in files.OrderByDescending(f=>f.Length).Take(250))report.Add(FormatBytes(x.Length),x.FullName,x.FullName);
        }else if(kind==2){
            int group=0;
            foreach(var matches in files.Where(f=>f.Length>0).GroupBy(f=>f.Length).Where(g=>g.Count()>1)){
                var digests=new Dictionary<string,List<string>>();
                foreach(var file in matches) {
                    try{
                        string sha=Digest(file.FullName,"SHA256",token);
                        if(!digests.ContainsKey(sha))digests[sha]=new List<string>();
                        digests[sha].Add(file.FullName);
                    }catch(IOException){scan.Skipped++;}catch(UnauthorizedAccessException){scan.Skipped++;}catch(InvalidOperationException){scan.Skipped++;}
                }
                foreach(var same in digests.Values.Where(d=>d.Count>1)){
                    group++;
                    foreach(var path in same)report.Add("组 "+group+"  ·  "+FormatBytes(matches.Key),path,path);
                }
                if(report.Rows.Count>=1500){scan.Limited=true;break;}
            }
        }else foreach(var pair in sizes.OrderByDescending(x=>x.Value))report.Add(FormatBytes(pair.Value),pair.Key,pair.Key);
        report.Info="总逻辑大小 "+FormatBytes(sum)+scan.Summary()+"  ·  仅分析，不删除";
        return report;
    }
    void DiskPage(){
        help.Text="重复文件先按长度分组，再用 SHA-256 核对。构建目录按名称筛选，仅供检查。双击可定位。";
        string[] names={"目录占用","最大 250 个文件","重复文件","构建与缓存目录"};
        for(int i=0;i<names.Length;i++){int which=i;ActionButton(names[i],()=>Work(t=>Analyze(dir,which,t)),which==0);}
    }
    internal sealed class CopyItem {
        internal string Source,Relative;internal long Time,Length;
    }
    internal static Report Plan(string src,string dst,CancellationToken token,List<CopyItem> plan) {
        src=Folder(src);dst=Folder(dst);
        Check(!Inside(src,dst) && !Inside(dst,src),"源与目标不能相同或互相包含。");
        var report=new Report("");var scan=new Scan();int conflicts=0;
        foreach(var file in scan.Walk(src,token,true).OfType<FileInfo>()){
            string rel=file.FullName.Substring(src.TrimEnd('\\').Length+1);
            try {
                string target=Destination(dst,rel,false);
                if(File.Exists(target)){
                    var old=new FileInfo(Local(target));
                    if(old.Length!=file.Length || old.LastWriteTimeUtc!=file.LastWriteTimeUtc){
                        conflicts++;report.Add("有差异 · 跳过",rel,file.FullName);
                    }
                }else{
                    plan.Add(new CopyItem{Source=file.FullName,Relative=rel,Time=file.LastWriteTimeUtc.Ticks,Length=file.Length});
                    report.Add("补充 "+FormatBytes(file.Length),rel,file.FullName);
                }
            }catch(IOException){scan.Skipped++;}catch(UnauthorizedAccessException){scan.Skipped++;}catch(InvalidOperationException){scan.Skipped++;}
            if(report.Rows.Count>=1500){scan.Limited=true;break;}
        }
        report.Info="计划新增 "+plan.Count+" 个文件，保留 "+conflicts+" 个差异文件"+scan.Summary();
        return report;
    }
    static string Destination(string dst,string relative,bool create) {
        string[] parts=relative.Split('\\');
        string path=Folder(dst);
        for(int i=0;i<parts.Length;i++){
            string part=parts[i];
            Check(part.Length>0 && part!="." && part!=".." && part.IndexOfAny(Path.GetInvalidFileNameChars())<0,"无效相对路径。");
            path=Path.Combine(path,part);
            if(i<parts.Length-1) {
                if(create)Directory.CreateDirectory(path);
                if(Directory.Exists(path))Folder(path);
                else Check(!File.Exists(path),"目标父级已有同名文件。");
            }
        }
        Check(Inside(dst,path) && !Directory.Exists(path),"目标不可用。");
        return path;
    }
    internal static Report ApplyPlan(string src,string dst,List<CopyItem> plan,CancellationToken token) {
        src=Folder(src);dst=Folder(dst);
        Check(!Inside(src,dst) && !Inside(dst,src),"目录互相包含。");
        var report=new Report("");int copied=0;
        foreach(var item in plan){
            token.ThrowIfCancellationRequested();
            string temp=null;
            try{
                string original=Local(item.Source);
                Check(Paths.Equals(Path.Combine(src,item.Relative),original),"源路径已变更");
                string dest=Destination(dst,item.Relative,true);
                Check(!File.Exists(dest),"目标已存在");
                string name=Path.Combine(Path.GetDirectoryName(dest),".arke-"+Guid.NewGuid().ToString("N")+".tmp");
                using(var input=new FileStream(original,FileMode.Open,FileAccess.Read,FileShare.Read)){
                    Check(input.Length==item.Length && File.GetLastWriteTimeUtc(original).Ticks==item.Time,"源文件已变更");
                    using(var output=new FileStream(name,FileMode.CreateNew,FileAccess.Write,FileShare.None)){
                        temp=name;
                        var buffer=new byte[131072];int n;
                        while((n=input.Read(buffer,0,buffer.Length))>0){token.ThrowIfCancellationRequested();output.Write(buffer,0,n);}
                    }
                }
                File.SetLastWriteTimeUtc(name,new DateTime(item.Time,DateTimeKind.Utc));
                Folder(Path.GetDirectoryName(dest));File.Move(name,dest);temp=null;
                report.Add("已复制",item.Relative,dest);copied++;
            }catch(OperationCanceledException){throw;}
            catch(Exception e){report.Add("未复制",item.Relative+"  ·  "+e.Message);}
            finally{if(temp!=null)try{File.Delete(temp);}catch(IOException){}}
        }
        report.Info="成功新增 "+copied+" / "+plan.Count+" 个文件。未覆盖或移除既有文件。";return report;
    }
    void SyncPage(){
        help.Text="从当前目录单向补充到下方目标。先预览，只新增列出的缺失文件。已存在的文件按大小和修改时间比较。";
        var target=Input(385,selected.Length==2 && selected.All(Directory.Exists)?selected[1]:"");
        string src=selected.Length==2 && selected.All(Directory.Exists)?selected[0]:dir;
        if(src!=dir)help.Text="源目录  "+src+"   →   下方目标。已有文件一律保留。";
        List<CopyItem> plan=null;string dest=null;Button copy=null;
        ActionButton("选择目标",()=>{using(var dialog=new FolderBrowserDialog()){if(dialog.ShowDialog(this)==DialogResult.OK)target.Text=dialog.SelectedPath;}});
        ActionButton("预览差异",()=>{
            dest=target.Text;plan=new List<CopyItem>();copy.Enabled=false;
            Work(t=>Plan(src,dest,t,plan),r=>copy.Enabled=plan.Count>0);
        },true);
        copy=ActionButton("仅复制缺失项",()=>{
            Check(dest==target.Text && plan!=null && plan.Count>0,"请重新预览。");
            if(!Confirm("从 "+src+"\n复制 "+plan.Count+" 个缺失文件到\n"+dest+" ？\n不会覆盖现有文件。"))return;
            copy.Enabled=false;Work(t=>ApplyPlan(src,dest,plan,t));
        });
        copy.Enabled=false;target.TextChanged+=(s,e)=>copy.Enabled=false;
    }
}
