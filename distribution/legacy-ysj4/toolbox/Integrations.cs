using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

internal sealed partial class Tools {
    internal static Report Identify(string cwd) {
        string root=Project(cwd);
        var report=new Report("工程目录  ·  "+root);
        report.Add("当前工程",root,root);
        foreach(string item in new[]{"SConstruct","SConscript","CMakeLists.txt","Cargo.toml","pyproject.toml","package.json","go.mod","Makefile","platformio.ini","Kconfig","rtconfig.py","build.py"}){
            string file=Path.Combine(root,item);
            if(File.Exists(file))report.Add(item,file,file);
        }
        foreach(var marker in new[]{".git",".svn"}){
            var repo=Repo(cwd,marker);
            if(repo!=null)report.Add(marker.Substring(1).ToUpperInvariant(),repo,repo);
        }
        return report;
    }
    internal static Report Vcs(string cwd,int which,CancellationToken token) {
        ThirdParty();
        bool svn=which==3;
        string repo=Repo(cwd,svn?".svn":".git");
        Check(repo!=null,"当前路径没有对应的版本库。");
        string args=svn?"status --non-interactive --ignore-externals .":
            "-c core.fsmonitor=false -c core.untrackedCache=false --no-pager "+
            new[]{"status --porcelain=v1 -b --ignore-submodules=all","log --oneline -n 30 --no-show-signature","diff --stat --no-ext-diff --no-textconv --ignore-submodules=all"}[which];
        var output=Run(NeedExe(svn?"svn.exe":"git.exe"),args,repo,token,30);
        return new Report(repo+"  ·  退出码 "+output.Code){Details=String.IsNullOrWhiteSpace(output.Error+output.Text)?"无输出":output.Text+"\n"+output.Error};
    }
    void ProjectsPage(){
        help.Text="识别工程文件和仓库根目录。只在可信项目中调用版本控制客户端，仓库配置可能调用本机程序。";
        ActionButton("识别工程",()=>Work(t=>Identify(dir)),true);
        var labels=new[]{"Git 状态","最近提交","差异统计","SVN 状态"};
        for(int i=0;i<labels.Length;i++){int index=i;ActionButton(labels[i],()=>Work(t=>Vcs(dir,index,t))).Enabled=Manual;}
        ActionButton("打开工程目录",()=>Launch(Path.Combine(Base,"arke.exe"),Quote(Project(dir)),Base));
        ShowReport(Identify(dir));
    }
    internal static string Template(string value,string cwd,string[] items) {
        Check(value.Length<=2048 && !value.Any(Char.IsControl),"无效模板。");
        var args=new List<string>();
        foreach(var arg in value.Split(new[]{' '},StringSplitOptions.RemoveEmptyEntries)){
            if(arg=="{dir}")args.Add(cwd);
            else if(arg=="{project}")args.Add(Project(cwd));
            else if(arg=="{file}"||arg=="{files}"){
                Check(items.Length>0,"请先选择文件。");
                args.AddRange(arg=="{file}"?items.Take(1):items.AsEnumerable());
            }else{
                Check(!arg.Contains("{") && !arg.Contains("}") && !arg.Contains("\""),"参数请以空格分隔，占位符需独立使用。");
                args.Add(arg);
            }
        }
        return String.Join(" ",args.Select(Quote));
    }
    void ExternalPage(){
        help.Text="选择可信 EXE，参数以空格分隔。支持 {dir}、{project}、{file}、{files}。双击载入配置，运行前确认。";
        var app=Input(345,"");var args=Input(230,"{dir}");
        Action refresh=()=>{
            var r=new Report("外部工具可独立访问网络。请勿将密码写入参数模板。");
            foreach(var item in Records().Where(x=>x.Kind=="tool"))r.Add(Path.GetFileName(item.Dir),item.Dir+"  "+item.Text,null,item);
            ShowReport(r);
        };
        activate=row=>{var x=(Entry)row.Tag;app.Text=x.Dir;args.Text=x.Text;};
        Break(ActionButton("选择程序",()=>{
            using(var dialog=new OpenFileDialog{Filter="应用程序|*.exe",CheckFileExists=true})
                if(dialog.ShowDialog(this)==DialogResult.OK)app.Text=Local(dialog.FileName);
        }));
        Func<string> exe=()=>{
            string path=Local(app.Text);Check(File.Exists(path)&&Paths.Equals(Path.GetExtension(path),".exe"),"请选择本地 EXE。");return path;
        };
        ActionButton("保存工具",()=>{
            string path=exe();var value=args.Text;
            Check(value.Length<=2048 && (value=="" || !Secret(value)),"请勿保存包含敏感参数的模板。");
            Records(all=>{if(!all.Any(x=>x.Kind=="tool"&&x.Dir==path&&x.Text==value))all.Add(new Entry{Kind="tool",Dir=path,Text=value});});refresh();
        });
        ActionButton("载入",()=>activate(Pick()));
        ActionButton("移除",()=>{var x=(Entry)Pick().Tag;Records(list=>list.RemoveAll(y=>y.Id==x.Id));refresh();});
        ActionButton("运行",()=>{
            ThirdParty();string path=exe(),line=Template(args.Text,dir,selected);
            if(Confirm("将运行外部程序，程序可以联网。\n\n"+path+"\n"+line+"\n\n目录  "+dir))Launch(path,line,dir);
        },true);
        refresh();
    }
    internal static string SshArguments(string destination,string port,bool sftp) {
        ThirdParty();
        int n;
        Check(Int32.TryParse(port,out n) && n>0 && n<=65535,"端口范围为 1 到 65535。");
        Check(destination.Length<=255 && Regex.IsMatch(destination,@"\A(?:[a-zA-Z0-9_][a-zA-Z0-9_.-]*@)?[a-zA-Z0-9][a-zA-Z0-9_.-]*\z"),"请输入主机名、IPv4 或 用户名@主机。");
        return (sftp?"-P ":"-p ")+n+" "+Quote(destination);
    }
    void OptionalPage(bool remote){
        help.Text=remote?"多标签 SSH 终端和双栏 SFTP。每次连接均需主动登录。仅连接你有权使用的主机。":"串口工具独立运行，选择设备后才打开。支持 UTF-8、HEX 及日志。";
        string folder=remote?"Remote":"Serial";
        var button=ActionButton(remote?"打开远程工作台":"打开串口终端",()=>{
            if(remote)ThirdParty();
            Check(IsEnabled(remote?"remote":"serial"),"此组件当前未启用。");
            string app=Path.Combine(Base,folder,"Arke"+folder+".exe");
            Check(File.Exists(app),"未安装组件，请在网络与隐私设置中重新选择。");
            Launch(app,remote?Quote(dir):"",Base);
        },true);
        ShowReport(new Report("启动后可独立关闭工具箱。"){
            Details=remote?"1   新建连接，选择收藏或输入主机和端口。\n\n2   从可信渠道核对首次连接指纹。\n\n3   左栏是本机，右栏是服务器，可选择或拖放文件。\n\n4   下方提供终端、任务历史及 Linux 资源页。":"打开前核对串口号、波特率和校验位。\n\n默认 115200 / 8N1，关闭硬件流控、DTR 和 RTS。日志保存在你指定的本地文件中。"
        });
    }
    void SshPage(){
        help.Text="通过 Windows OpenSSH 打开独立终端。目标可以是外网。密码、密钥和远程命令不在此处保存。";
        var dest=Input(300,"");var port=Input(85,"22");
        foreach(bool sftp in new[]{false,true}) {
            string name=sftp?"sftp":"ssh";
            ActionButton(name.ToUpperInvariant(),()=>{
                string args=SshArguments(dest.Text.Trim(),port.Text,sftp);
                string app=Path.Combine(Environment.SystemDirectory,"OpenSSH",name+".exe");
                Check(File.Exists(app),"未安装 Windows OpenSSH 客户端。");
                if(Confirm("连接 "+dest.Text.Trim()+"  ("+port.Text+") ？\n客户端将读取本机 SSH 配置，请核对主机指纹。"))Launch(app,args,dir);
            },!sftp);
        }
    }
}
