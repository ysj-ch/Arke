using System;
using System.IO;
using System.Diagnostics;
using System.Drawing;
using System.Text;
using System.Linq;
using System.Threading.Tasks;
using System.Windows.Forms;

internal sealed partial class Desk {
    readonly TextBox task=Ui.Input(390);
    readonly ComboBox history=new ComboBox{Width=312,DropDownStyle=ComboBoxStyle.DropDownList,DropDownWidth=655,Margin=new Padding(4,7,4,3)};
    readonly CheckBox remember=new CheckBox{Text="记录此任务",AutoSize=true,Margin=new Padding(5,8,4,4)};
    readonly CheckBox autoRefresh=new CheckBox{Text="此页每 15 秒采样",AutoSize=true,Margin=new Padding(5,8,4,4)};
    readonly TextBox taskOut=Report(),resourceOut=Report();
    DateTime nextMonitor;
    static TextBox Report()=>new TextBox{Dock=DockStyle.Fill,Multiline=true,ReadOnly=true,WordWrap=false,ScrollBars=ScrollBars.Both,
        BackColor=Color.FromArgb(243,247,252),ForeColor=Ui.Ink,Font=new Font("Consolas",10)};
    void SetupJobs(){
        var line=Ui.Bar();
        var presets=new ComboBox{Width=158,DropDownStyle=ComboBoxStyle.DropDownList,Margin=new Padding(4,7,3,4)};
        presets.Items.AddRange(new[]{"任务模板","scons -j4","cmake --build build -j4","make -j4","cargo build --locked","ctest --test-dir build","git status -sb","sh ./deploy.sh"});
        presets.SelectedIndex=0;
        presets.SelectedIndexChanged+=(s,e)=>{if(presets.SelectedIndex>0)task.Text=presets.Text;};
        history.SelectedIndexChanged+=(s,e)=>{if(history.SelectedIndex>0)task.Text=history.Text;};
        line.Controls.AddRange(new Control[]{presets,task,Ui.Button("运行任务",RunTask,true),remember,Ui.Text("单次执行，限时 10 分钟")});
        var line2=Ui.Bar();line2.Controls.AddRange(new Control[]{Ui.Text("当前账户与目录"),history,Ui.Button("清空此处",()=>{
            if(Ui.Confirm("仅清空当前远程账户和目录的任务历史？")){
                Book.Open(b=>b.History.RemoveAll(x=>x.Account==Profile.Account&&x.Folder==remote));RefreshHistory();
            }
        }),Ui.Text("只记录显式勾选的任务。终端按键不会写入历史。")});
        actionsPage.Controls.Add(taskOut);actionsPage.Controls.Add(line2);actionsPage.Controls.Add(line);
        var bar=Ui.Bar();
        bar.Controls.AddRange(new Control[]{Ui.Button("查询资源",Monitor,true),autoRefresh,Ui.Text("按需读取 /proc 和 df，网络为接口累计流量。")});
        autoRefresh.CheckedChanged+=(s,e)=>{if(autoRefresh.Checked)nextMonitor=DateTime.MinValue;};
        monitorPage.Controls.Add(resourceOut);monitorPage.Controls.Add(bar);
    }
    void RefreshHistory(){
        history.Items.Clear();history.Items.Add("选择历史任务，只填入不执行");
        foreach(var h in Book.Open().History.Where(x=>x.Account==Profile.Account && x.Folder==remote))history.Items.Add(h.Text);
        history.SelectedIndex=0;
    }
    static string Lines(string s)=>s.Replace("\r\n","\n").Replace("\n","\r\n").Replace('\0','·');
    void RunTask(){
        string line=task.Text.Trim();Gate.Require(Gate.Plain(line,2048),"请输入一条有效的远程命令。");
        string folder=remote;
        if(!Ui.Confirm("仅在可信项目执行。服务器端进程可能在取消后继续运行。\n\n"+Profile.Account+"\n"+folder+"\n\n"+line))return;
        bool save=remember.Checked;remember.Checked=false;
        taskOut.Text="正在执行…";
        Work("执行任务",t=>link.Execute(folder,line,t),result=>{
            taskOut.Text=Lines(result.Text);
            string code="退出码 "+(result.Status?.ToString()??"未知");
            status.Text=code;
            if(save){
                status.Text=code+(Book.Remember(Profile,folder,line)?"   ·   已记录":"   ·   未记录，可能含敏感参数");
                RefreshHistory();
            }
        });
    }
    void Monitor(){
        nextMonitor=DateTime.UtcNow.AddSeconds(15);
        Work("资源查询",t=>link.Execute(remote,Link.MonitorScript,t,12),r=>{
            resourceOut.Text=DateTime.Now.ToString("G")+"  ·  "+Profile.Account+"\r\n\r\n"+Lines(r.Text);
            if(r.Status!=0)autoRefresh.Checked=false;
        });
    }
    void Edit(){
        var files=Selection(there);Gate.Require(files.Length==1 && !files[0].Folder,"请选择一个 UTF-8 文本文件。");
        Work("读取远程文本",t=>link.ReadText(files[0].Path,t),Editor);
    }
    void Editor(Link.Revision rev){
        using(var box=Ui.Window("远程编辑   /   "+Profile.Account+"   "+rev.Path,900,600)){
            var editor=new TextBox{Multiline=true,AcceptsTab=true,AcceptsReturn=true,WordWrap=false,MaxLength=Link.TextLimit,
                ScrollBars=ScrollBars.Both,Dock=DockStyle.Fill,Font=new Font("Consolas",11),Text=Lines(rev.Text)};
            bool dirty=false,saving=false,committed=false;
            string temp=null;
            string Content()=>rev.Text.Contains("\r\n")?editor.Text:editor.Text.Replace("\r\n","\n");
            editor.TextChanged+=(s,e)=>dirty=true;
            var bar=Ui.Bar();
            var save=Ui.Button("检查冲突并写回",()=>{},true);
            save.Click+=async(s,e)=>{
                if(saving || !Ui.Confirm("替换远端文件？仅在内容与权限仍匹配时尝试原子替换。\n"+Profile.Account+"\n"+rev.Path+
                    "\n\n会生成新文件，扩展属性和硬链接关系可能变化。"))return;
                EnsureUiContext();saving=true;editor.ReadOnly=true;bar.Enabled=false;
                try{
                    string text=Content();
                    await Task.Run(()=>link.SaveText(rev,text,job.Token));
                    committed=true;dirty=false;box.Close();
                }catch(Exception ex){Ui.Alert("未确认保存成功。"+ex.Message);}
                finally{saving=false;if(!box.IsDisposed){editor.ReadOnly=false;bar.Enabled=true;}}
            };
            var reload=Ui.Button("读回本地修改",()=>{
                Gate.Require(temp!=null && File.Exists(temp),"请先打开 VS Code，并在编辑器中保存。");
                Gate.Local(temp,false);Gate.Require(new FileInfo(temp).Length<=Link.TextLimit,"文件超过 2 MiB。");
                if(!dirty||Ui.Confirm("用本地临时文件内容替换编辑区？"))editor.Text=Lines(File.ReadAllText(temp,new UTF8Encoding(false,true)));
            });reload.Enabled=false;
            var code=Ui.Button("用 VS Code 编辑",()=>{
                Gate.Require(temp==null,"当前编辑已有临时副本。");
                if(!Ui.Confirm("即将在本机生成明文临时副本并打开 VS Code。程序或扩展可能保留备份或访问网络。保存后请读回修改。"))return;
                using(var pick=new OpenFileDialog{Filter="Visual Studio Code|Code.exe",Title="选择已安装的 Code.exe"}){
                    if(pick.ShowDialog(box)!=DialogResult.OK)return;
                    string exe=Gate.Local(pick.FileName,false);Gate.Require(Path.GetFileName(exe).Equals("Code.exe",StringComparison.OrdinalIgnoreCase),"请选择 Code.exe。");
                    string dir=Path.Combine(Gate.Data,"edit");Directory.CreateDirectory(dir);Gate.Local(dir);
                    temp=Path.Combine(dir,Guid.NewGuid().ToString("N")+".txt");
                    File.WriteAllText(temp,Content(),new UTF8Encoding(false));
                    using(Process.Start(new ProcessStartInfo(exe,"--new-window \""+temp+"\""){UseShellExecute=false,WorkingDirectory=dir})){}
                    reload.Enabled=true;
                }
            });
            bar.Controls.AddRange(new Control[]{save,code,reload,Ui.Text("UTF-8   ·   关闭后清理临时副本")});
            box.FormClosing+=(s,e)=>{
                if(!committed && (saving || ((dirty||temp!=null) && !Ui.Confirm("放弃未写回的修改并关闭编辑器？"))))e.Cancel=true;
            };
            box.Controls.Add(editor);box.Controls.Add(bar);
            try{box.ShowDialog(this);}
            finally{if(temp!=null)try{File.Delete(temp);}catch(Exception){Ui.Alert("请手动清理本机临时副本  "+temp);}}
            if(committed)status.Text="已写回 "+rev.Path+"，可刷新查看。";
        }
    }
}
