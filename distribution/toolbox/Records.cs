using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Security.Cryptography;
using System.Text.RegularExpressions;
using System.Windows.Forms;

internal sealed partial class Tools {
    internal sealed class Entry {
        internal string Id=Guid.NewGuid().ToString("N"),Kind="",Dir="",Scope="",Text="",Shell="",Result="";
        internal int Count;
        internal bool Pin;
        internal long When;
    }
    internal static string StorePath {get{return Path.Combine(Data,"records.bin");}}
    internal static List<Entry> Records(Action<List<Entry>> edit=null) {
        using(var gate=new Mutex(false,@"Local\ArkeYSJToolRecords")){
            try{Check(gate.WaitOne(3000),"其他窗口正在保存，请稍后重试。");}catch(AbandonedMutexException){}
            try {
                var records=new List<Entry>();
                if(File.Exists(StorePath)){
                    Check(new FileInfo(StorePath).Length<=8388608,"记录文件过大。");
                    var data=ProtectedData.Unprotect(File.ReadAllBytes(StorePath),null,DataProtectionScope.CurrentUser);
                    using(var r=new BinaryReader(new MemoryStream(data),Encoding.UTF8)){
                        Check(r.ReadString()=="ArkeTools/1","不支持的记录版本。");
                        int n=r.ReadInt32();Check(n>=0 && n<=720,"记录数量异常。");
                        for(int i=0;i<n;i++)records.Add(new Entry{Id=r.ReadString(),Kind=r.ReadString(),Dir=r.ReadString(),Scope=r.ReadString(),
                            Text=r.ReadString(),Shell=r.ReadString(),Result=r.ReadString(),Count=r.ReadInt32(),Pin=r.ReadBoolean(),When=r.ReadInt64()});
                    }
                }
                if(edit==null)return records;
                edit(records);
                Check(records.Count<=720,"收藏或配置过多，请先清理。");
                Directory.CreateDirectory(Data);
                string temp=StorePath+"."+Guid.NewGuid().ToString("N");
                using(var data=new MemoryStream()){
                    using(var w=new BinaryWriter(data,Encoding.UTF8,true)){
                        w.Write("ArkeTools/1");w.Write(records.Count);
                        foreach(var entry in records){
                            w.Write(entry.Id);w.Write(entry.Kind);w.Write(entry.Dir);w.Write(entry.Scope);w.Write(entry.Text);
                            w.Write(entry.Shell);w.Write(entry.Result);w.Write(entry.Count);w.Write(entry.Pin);w.Write(entry.When);
                        }
                    }
                    Check(data.Length<8000000,"记录过大，请先清理。");
                    try{
                        File.WriteAllBytes(temp,ProtectedData.Protect(data.ToArray(),null,DataProtectionScope.CurrentUser));
                        if(File.Exists(StorePath))File.Replace(temp,StorePath,null);else File.Move(temp,StorePath);
                    }finally{if(File.Exists(temp))File.Delete(temp);}
                }
                return records;
            }finally{gate.ReleaseMutex();}
        }
    }
    internal static bool Secret(string line) {
        return String.IsNullOrWhiteSpace(line) || line.Length>2048 || line.Any(Char.IsControl) || Regex.IsMatch(line,
            @"pass(word|wd|phrase)?|token|secret|credential|bearer|authorization|api[-_]?key|private[-_]?key|access[-_]?key|cookie|://\S+@|(?:^|\s)(?:-p|-u|/p|/user:|--auth)|\b(?:gh[pousr]_|sk-|AKIA)\S+|密码|密钥",
            RegexOptions.IgnoreCase|RegexOptions.CultureInvariant,TimeSpan.FromMilliseconds(100));
    }
    internal static bool Remember(string cwd,string line,string shell,string result) {
        if(!History || Secret(line))return false;
        string project=Project(cwd);
        Records(list=>{
            var entry=list.FirstOrDefault(x=>x.Kind=="cmd" && Paths.Equals(x.Dir,cwd) && x.Text==line && x.Shell==shell);
            if(entry==null){entry=new Entry{Kind="cmd",Dir=cwd,Scope=project,Text=line,Shell=shell};list.Add(entry);}
            entry.When=DateTime.UtcNow.Ticks;entry.Result=result;entry.Count++;
            var expired=list.Where(x=>x.Kind=="cmd"&&!x.Pin).OrderByDescending(x=>x.When).Skip(500).ToList();
            foreach(var old in expired)list.Remove(old);
        });
        return true;
    }
    internal static IEnumerable<Entry> Commands(IEnumerable<Entry> all,string cwd,int scope,string keyword){
        string project=Project(cwd);
        return all.Where(x=>x.Kind=="cmd" && (scope==0?Paths.Equals(x.Dir,cwd):scope==1?Paths.Equals(x.Scope,project):scope==2||x.Pin)
            && x.Text.IndexOf(keyword,StringComparison.OrdinalIgnoreCase)>=0).OrderByDescending(x=>x.Pin).ThenByDescending(x=>x.When);
    }
    internal static string Powershell {get{return Path.Combine(Environment.SystemDirectory,@"WindowsPowerShell\v1.0\powershell.exe");}}
    internal static Output Command(string cwd,string command,CancellationToken token) {
        Check(!String.IsNullOrWhiteSpace(command) && command.Length<=2048 && !command.Any(Char.IsControl),"请输入单行命令，最多 2048 字符。");
        string script="[Console]::OutputEncoding=[Text.UTF8Encoding]::new($false)\n"+command+
            "\nif (!$?) { if ($LASTEXITCODE) {exit $LASTEXITCODE} else {exit 1} }";
        return Run(Powershell,"-NoLogo -NoProfile -NonInteractive -Command "+Quote(script),cwd,token,120);
    }
    void CommandsPage(){
        help.Text=History?"历史仅存本机。双击填入命令，核对后才运行。请勿输入密码。":"历史记录已关闭。在「网络与隐私 → 选择工具组件」中可启用，原记录仍可清理。";
        var scope=Choice("当前目录","所属项目","全部目录","已固定");
        var keyword=Input(165,"");keyword.AccessibleName="筛选历史命令";
        actions.Controls.Add(new Label{Text="筛选",AutoSize=true,Margin=new Padding(2,10,6,0)});
        actions.Controls.SetChildIndex(keyword,2);
        var input=new TextBox{Width=430,MaxLength=2048,Margin=new Padding(3,7,5,3)};
        input.AccessibleName="PowerShell 命令";
        var skip=new CheckBox{Text="本次不记录",AutoSize=true,Margin=new Padding(4,8,4,3),Checked=!History,Enabled=History};
        Action refresh=()=>{
            var result=new Report("");
            foreach(var x in Commands(Records(),dir,scope.SelectedIndex,keyword.Text)){
                result.Add((x.Pin?"★ ":"")+x.Text,x.Shell+"  ·  "+x.Result+"  ·  "+x.Count+" 次  ·  "+
                    new DateTime(x.When,DateTimeKind.Utc).ToLocalTime().ToString("g")+"  ·  "+x.Dir,null,x);
            }
            result.Info=result.Rows.Count+" 条记录。命令将在顶部所示目录中运行。";
            ShowReport(result);
        };
        scope.SelectedIndexChanged+=(s,e)=>Safe(refresh);
        keyword.TextChanged+=(s,e)=>Safe(refresh);
        activate=row=>{input.Text=((Entry)row.Tag).Text;input.Focus();input.SelectionStart=input.Text.Length;};
        ActionButton("填入",()=>activate(Pick()));
        ActionButton("固定 / 取消",()=>{var x=(Entry)Pick().Tag;Records(list=>{var item=list.Single(y=>y.Id==x.Id);item.Pin=!item.Pin;});refresh();});
        ActionButton("移除",()=>{var x=(Entry)Pick().Tag;Records(list=>list.RemoveAll(y=>y.Id==x.Id));refresh();});
        Break(ActionButton("清空范围",()=>{
            if(!Confirm("删除所选范围和筛选条件内的命令记录，包括固定项？"))return;
            Records(list=>{var set=Commands(list,dir,scope.SelectedIndex,keyword.Text).ToList();list.RemoveAll(set.Contains);});refresh();
        }));
        actions.Controls.Add(input);actions.Controls.Add(skip);
        ActionButton("运行 PowerShell",()=>{
            ThirdParty();
            string line=input.Text;
            if(!Confirm("在以下目录运行 PowerShell？命令可修改文件或联网。\n\n"+dir+"\n\n"+line))return;
            bool remember=!skip.Checked;
            Work(t=>{
                var output=Command(dir,line,t);
                bool saved=remember && Remember(dir,line,"PowerShell","退出码 "+output.Code);
                return new Report("退出码 "+output.Code+(saved?"  ·  已记录":"  ·  未记录")){Details=output.Text+"\n"+output.Error};
            },result=>{refresh();var shown=new Report(result.Info){Details=result.Details};foreach(ListViewItem row in rows.Items)shown.Rows.Add((Row)row.Tag);ShowReport(shown);});
        },true).Enabled=Manual;
        var terminal=ActionButton("独立终端",()=>{ThirdParty();Launch(Powershell,"-NoLogo -NoProfile",dir);});
        terminal.Enabled=Manual;Break(terminal);
        var template=Choice("常用命令模板","git status -sb","git diff --stat","cmake --build build","scons -j4","cargo test --locked","python -m pytest","Get-ChildItem -Force");
        template.SelectedIndexChanged+=(s,e)=>{if(template.SelectedIndex>0)input.Text=template.Text;};
        ActionButton("插入目录",()=>input.SelectedText=PsLiteral(dir));
        ActionButton("插入选择",()=>input.SelectedText=String.Join(" ",selected.Select(PsLiteral)));
        ActionButton("复制命令",()=>{if(input.Text.Length>0)Clipboard.SetText(input.Text);});
        string draft="";
        input.KeyDown+=(s,e)=>{
            if(e.KeyCode!=Keys.Up && e.KeyCode!=Keys.Down)return;
            int at=rows.SelectedIndices.Count>0?rows.SelectedIndices[0]:-1;
            if(at<0){
                if(e.KeyCode==Keys.Down || rows.Items.Count==0)return;
                draft=input.Text;
            }
            int next=e.KeyCode==Keys.Up?at+1:at-1;
            if(next>=0 && next<rows.Items.Count){
                rows.Items[next].Selected=true;rows.EnsureVisible(next);activate((Row)rows.Items[next].Tag);
            }else if(next<0){rows.SelectedIndices.Clear();input.Text=draft;input.SelectionStart=input.Text.Length;}
            e.SuppressKeyPress=true;
        };
        refresh();
        if(Visible)input.Focus();
    }
    static string PsLiteral(string path){return "'"+path.Replace("'","''")+"'";}
    void WorkspacePage(){
        help.Text="输入组名，将当前目录或选中的目录加入工作区。双击单个目录定位。";
        var name=Input(215,Path.GetFileName(dir).Length==0?"我的工作区":Path.GetFileName(dir));
        Action refresh=()=>{
            var report=new Report("本地工作区  ·  打开组时最多启动 8 个目录。");
            foreach(var x in Records().Where(x=>x.Kind=="group").OrderBy(x=>x.Text))report.Add(x.Text,x.Dir,x.Dir,x);
            ShowReport(report);
        };
        ActionButton("添加到组",()=>{
            string key=name.Text.Trim();Check(key.Length>0 && key.Length<=80,"请输入 1 到 80 个字符的名称。");
            var folders=selected.Where(Directory.Exists).DefaultIfEmpty(dir).Distinct(Paths).ToList();
            Records(list=>{foreach(var path in folders)if(!list.Any(x=>x.Kind=="group" && x.Text==key && Paths.Equals(x.Dir,path)))list.Add(new Entry{Kind="group",Dir=path,Text=key});});
            refresh();
        },true);
        ActionButton("打开选中组",()=>{
            string key=Pick().A;
            var group=Records().Where(x=>x.Kind=="group" && x.Text==key).Take(8).Select(x=>Folder(x.Dir)).ToArray();
            foreach(string folder in group)Launch(Path.Combine(Base,"arke.exe"),Quote(folder),Base);
        });
        ActionButton("移除目录",()=>{var entry=(Entry)Pick().Tag;Records(list=>list.RemoveAll(x=>x.Id==entry.Id));refresh();});
        refresh();
    }
}
