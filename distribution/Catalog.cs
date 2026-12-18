using System;
using System.Linq;
using System.Collections.Generic;
using System.Drawing;
using System.Windows.Forms;

internal static class Catalog {
    internal static readonly bool CanRemote=Build.Max==2;
    internal static readonly string[] Keys={
        "search","files","preview","projects","disk","sync","workspaces","commands","external","ssh","remote","serial"
    };
    internal static readonly string[] Labels={
        "搜索  ·  文件名、内容、Everything、ripgrep",
        "文件工具  ·  哈希校验、双文件比较、占用进程",
        "工程预览  ·  BIN、Intel HEX、ELF、日志和文本",
        "项目  ·  识别工程、Git 与 SVN 本地状态",
        "磁盘分析  ·  大文件、重复文件、构建目录",
        "目录同步  ·  预览差异，仅复制缺少的文件",
        "工作区  ·  保存、恢复本地目录组",
        "本地终端与目录命令  ·  PowerShell、CMD、WSL、历史",
        "外部工具  ·  自定义程序与参数（仅手动联网模式）",
        "系统 SSH / SFTP  ·  独立 OpenSSH 窗口（手动模式）",
        "远程工作台  ·  内嵌 SSH、SFTP、构建与监控（手动模式）",
        "串口终端  ·  文本、HEX、时间戳、本地日志（可离线）"
    };
    internal const string Defaults="search,files,preview,projects,disk,sync,workspaces,commands";
    internal static HashSet<string> Enabled(string value) {
        return new HashSet<string>(Keys.Intersect(value.Split(',')));
    }
    internal static string Options(string selected,bool save) {
        var enabled=Enabled(selected);
        return "tools="+String.Join(",",Keys.Where(enabled.Contains))+"\nhistory="+
            (save && enabled.Contains("commands")?"1":"0")+"\n";
    }
    internal static string Summary(string selected,bool save) {
        return Enabled(selected).Count+" 项已启用  ·  命令记录"+(save?"开启":"关闭");
    }
    internal static void Choose(Form owner,ref string value,ref bool save,int mode) {
        using(var box=new Form{Text="选择 Arke 工具",ClientSize=new Size(584,540),Font=owner.Font,
            BackColor=Color.White,StartPosition=FormStartPosition.CenterParent,FormBorderStyle=FormBorderStyle.FixedDialog,
            MaximizeBox=false,MinimizeBox=false,AutoScaleMode=AutoScaleMode.Dpi}) {
            var enabled=Enabled(value);
            var list=new CheckedListBox{Left=21,Top=50,Width=542,Height=288,CheckOnClick=true,BorderStyle=BorderStyle.FixedSingle};
            for(int i=0;i<Keys.Length;i++)list.Items.Add(Labels[i],enabled.Contains(Keys[i]));
            if(!CanRemote)list.Items[10]="远程工作台  ·  当前安装包未包含";
            var history=new CheckBox{Left=23,Top=339,Width=535,Height=32,Text="在本机加密保存地址栏和工具箱的已运行命令",Checked=save,Enabled=enabled.Contains("commands")};
            list.ItemCheck+=(s,e)=>{if(!CanRemote && Keys[e.Index]=="remote")e.NewValue=CheckState.Unchecked;if(Keys[e.Index]=="commands"){history.Enabled=e.NewValue==CheckState.Checked;if(!history.Enabled)history.Checked=false;}};
            var hint=new Label{Left=24,Top=375,Width=535,Height=76,Text="敏感参数过滤可能遗漏，请勿在命令中输入密码。独立终端内的输入不记录。"+(mode==2?"外部程序可自行联网。":"当前模式下不启动外部命令、第三方搜索或 SSH。")};
            var ok=new Button{Left=432,Top=470,Width=125,Height=40,Text="确定",DialogResult=DialogResult.OK};
            var cancel=new Button{Left=309,Top=470,Width=109,Height=40,Text="取消",DialogResult=DialogResult.Cancel};
            var clear=new Button{Left=21,Top=470,Width=116,Height=40,Text="全部关闭"};
            clear.Click+=(s,e)=>{for(int i=0;i<Keys.Length;i++)list.SetItemChecked(i,false);};
            box.Controls.AddRange(new Control[]{new Label{Left=21,Top=15,Width=556,Height=28,Text="地址栏终端或 Alt + F12 打开面板。可在安装后修改组件。"},list,history,hint,ok,cancel,clear});
            box.CancelButton=cancel;
            if(box.ShowDialog(owner)==DialogResult.OK) {
                value=String.Join(",",list.CheckedIndices.Cast<int>().Select(i=>Keys[i]));
                save=history.Enabled && history.Checked;
            }
        }
    }
}
