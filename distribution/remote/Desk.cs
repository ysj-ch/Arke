using System;
using System.IO;
using System.Text;
using System.Linq;
using System.Drawing;
using System.Threading;
using System.Threading.Tasks;
using System.Collections.Generic;
using System.Windows.Forms;
using Timer=System.Windows.Forms.Timer;

internal sealed partial class Desk : TabPage {
    internal readonly Profile Profile;
    readonly Link link;
    readonly CancellationTokenSource lifetime=new CancellationTokenSource();
    CancellationTokenSource job;
    readonly Timer tick=new Timer{Interval=550};
    readonly Label status=new Label{Dock=DockStyle.Fill,ForeColor=Ui.Ink,TextAlign=ContentAlignment.MiddleLeft,AutoEllipsis=true};
    readonly Button stop;
    readonly TabControl lower=new TabControl{Dock=DockStyle.Fill};
    readonly ListView here=Grid(),there=Grid();
    readonly TextBox localPath=Ui.Input(300),remotePath=Ui.Input(300);
    readonly CheckBox follow=new CheckBox{Text="跟随终端",AutoSize=true,Margin=new Padding(6,9,3,5)};
    readonly TabPage consolePage=new TabPage(" SSH 终端 ");
    readonly TabPage actionsPage=new TabPage(" 任务与历史 ");
    readonly TabPage monitorPage=new TabPage(" Linux 资源 ");
    readonly SplitContainer files=new SplitContainer{Dock=DockStyle.Fill};
    string local,remote,pendingPath;
    bool up,busy,ended;
    DateTime nextHint;
    internal bool Active=>!ended;
    static ListView Grid(){
        var grid=new ListView{View=View.Details,Dock=DockStyle.Fill,FullRowSelect=true,HideSelection=false,ShowItemToolTips=true,AllowDrop=true};
        grid.Columns.Add("名称",255);grid.Columns.Add("字节",92,HorizontalAlignment.Right);grid.Columns.Add("修改时间",160);
        grid.Resize+=(s,e)=>grid.Columns[0].Width=Math.Max(132,grid.ClientSize.Width-275);
        return grid;
    }
    internal Desk(Profile profile,string root,bool integrated=false){
        Profile=profile;link=new Link(profile);local=root;remote="/";Text=profile.Name+"   ·   连接中";BackColor=Color.White;Padding=new Padding(5);
        if(integrated)InitDock();else{
        var main=new SplitContainer{Dock=DockStyle.Fill,Orientation=Orientation.Horizontal,Size=new Size(1100,720),SplitterDistance=340,SplitterWidth=6};
        main.Panel1MinSize=185;main.Panel2MinSize=180;
        main.Panel1.Controls.Add(files);main.Panel2.Controls.Add(lower);
        lower.TabPages.AddRange(new[]{consolePage,actionsPage,monitorPage});files.SplitterWidth=6;
        Controls.Add(main);}
        var bottom=new Panel{Dock=DockStyle.Bottom,Height=integrated?30:39,Padding=new Padding(5,2,5,1)};
        stop=Ui.Button("停止操作",()=>job?.Cancel());stop.Dock=DockStyle.Right;stop.Enabled=false;
        bottom.Controls.Add(status);bottom.Controls.Add(stop);
        Controls.Add(bottom);
        SetupFiles(false,files.Panel1);SetupFiles(true,files.Panel2);SetupJobs();
        files.Enabled=lower.Enabled=false;
        here.DoubleClick+=(s,e)=>Ui.Safe(()=>OpenSelected(false));there.DoubleClick+=(s,e)=>Ui.Safe(()=>OpenSelected(true));
        string dragId=Guid.NewGuid().ToString("N");
        bool Mine(IDataObject data,string id)=>data.GetDataPresent(id+dragId,false);
        here.ItemDrag+=(s,e)=>here.DoDragDrop(new DataObject("Arke.Local"+dragId,"local"),DragDropEffects.Copy);
        there.ItemDrag+=(s,e)=>there.DoDragDrop(new DataObject("Arke.Remote"+dragId,"remote"),DragDropEffects.Copy);
        there.DragEnter+=(s,e)=>e.Effect=Mine(e.Data,"Arke.Local")||e.Data.GetDataPresent(DataFormats.FileDrop,false)?DragDropEffects.Copy:DragDropEffects.None;
        there.DragDrop+=(s,e)=>Ui.Safe(()=>{
            if(Mine(e.Data,"Arke.Local"))Upload(Selection(here).Select(x=>x.Path).ToArray());
            else if(e.Data.GetData(DataFormats.FileDrop,false) is string[] drop)Upload(drop);
        });
        here.DragEnter+=(s,e)=>e.Effect=Mine(e.Data,"Arke.Remote")?DragDropEffects.Copy:DragDropEffects.None;
        here.DragDrop+=(s,e)=>Ui.Safe(()=>{if(Mine(e.Data,"Arke.Remote"))Download();});
        tick.Tick+=(s,e)=>Ui.Safe(Poll);
        status.Text="正在连接 "+Profile.Account;
    }
    static void EnsureUiContext(){
        if(!(SynchronizationContext.Current is WindowsFormsSynchronizationContext))
            SynchronizationContext.SetSynchronizationContext(new WindowsFormsSynchronizationContext());
    }
    internal async void Start(string password,string key){
        EnsureUiContext();
        try{
            if(transferPage==null)files.SplitterDistance=Math.Max(150,files.Width/2);
            bool Confirm(string print){
                if(ended||IsDisposed)return false;
                return (bool)Invoke(new Func<bool>(()=>!ended&&Ui.Confirm("首次连接  "+Profile.Endpoint+
                    "\n\n"+print+"\n\n请与服务器管理员提供的指纹逐字核对。相符时才确认并保存。")));
            }
            await Task.Run(()=>link.Connect(password,key,Confirm,lifetime.Token));
            password=null;if(ended){_=Task.Run(()=>link.Dispose());return;}
            up=true;remote=link.Initial;files.Enabled=lower.Enabled=true;Text=Profile.Name+"   ·   "+Profile.Host;
            var term=new Terminal(link);term.Dock=DockStyle.Fill;consolePage.Controls.Add(term);
            term.DirectoryHint+=p=>{if(follow.Checked && p!=remote)pendingPath=p;};
            term.Failure+=msg=>status.Text=msg;
            if(DockNotify!=null){
                term.SendToBack();term.Shortcut+=DockNotify;
                term.BecameReady+=()=>{term.Theme(hostDark,hostFont);term.EscapeToHost(escapeHost);};
                Text="SSH  ·  "+Profile.Account;
            }
            _=term.Start();tick.Start();Browse(remote,true);
        }catch(Exception e){
            if(!ended){status.Text=e.Message;End();Ui.Alert("连接失败。"+e.Message);}
        }finally{password=null;}
    }
    internal void Disconnect(){
        if(!ended&&Ui.Confirm("断开 "+Profile.Account+"？未完成的操作会停止。"))End();
    }
    internal void End(){
        if(ended)return;
        ended=true;tick.Stop();lifetime.Cancel();job?.Cancel();
        files.Enabled=lower.Enabled=stop.Enabled=false;
        Text=Profile.Name+"   ·   已断开";status.Text=(link.Reason??"已断开")+"。可选择「重新连接」。";
        if(up)_=Task.Run(()=>link.Dispose());
    }
    protected override void Dispose(bool disposing){if(disposing){End();tick.Dispose();}base.Dispose(disposing);}
    void Poll(){
        if(!link.Live || !Gate.Allowed()){End();return;}
        if(busy)return;
        if(pendingPath!=null && follow.Checked && DateTime.UtcNow>=nextHint){
            var path=pendingPath;pendingPath=null;nextHint=DateTime.UtcNow.AddSeconds(1);
            Browse(path,false,syncMode==2);return;
        }
        if(Visible && FindForm()?.WindowState!=FormWindowState.Minimized && autoRefresh.Checked
            && lower.SelectedTab==monitorPage && DateTime.UtcNow>=nextMonitor)Monitor();
    }
    internal async void Work<T>(string label,Func<CancellationToken,T> run,Action<T> finish){
        if(ended||busy)return;
        EnsureUiContext();
        busy=true;status.Text=label;stop.Enabled=true;files.Enabled=actionsPage.Enabled=monitorPage.Enabled=false;
        job=CancellationTokenSource.CreateLinkedTokenSource(lifetime.Token);
        try{
            var result=await Task.Run(()=>run(job.Token));job.Token.ThrowIfCancellationRequested();
            if(!ended){
                status.Text="已完成";finish(result);
                if(label!="资源查询" && label!="读取目录")RecordJob(label+"    "+status.Text);
            }
        }catch(OperationCanceledException){RecordJob(label+"    已取消");if(!ended)status.Text="已取消。已完成的文件和服务器端作业可能保留。";}
        catch(Exception e){if(!ended){status.Text=label+"失败  ·  "+e.Message;RecordJob(label+"    失败");if(label=="资源查询")autoRefresh.Checked=false;else Ui.Alert(status.Text);}}
        finally{
            busy=false;job.Dispose();job=null;
            if(!ended){stop.Enabled=false;files.Enabled=actionsPage.Enabled=monitorPage.Enabled=true;}
        }
    }
    void SetupFiles(bool far,Control panel){
        var list=far?there:here;var path=far?remotePath:localPath;
        var bar=Ui.Bar();if(!far)bar.Controls.Add(Ui.Text("本机"));
        bar.Controls.Add(Ui.Button("上级",()=>{
            if(far)Browse(Link.Parent(remote),false);else LocalBrowse(Directory.GetParent(local)?.FullName??local);
        }));
        bar.Controls.Add(Ui.Button("刷新",()=>{if(far)Browse(remote,false);else LocalBrowse(local);}));
        if(far){
            bar.Controls.Add(Ui.Button("↓ 下载",Download,true));
            bar.Controls.Add(Ui.Button("编辑",Edit));
            bar.Controls.Add(Ui.Button("终端 cd",()=>SendCommand(Gate.Cd(remote))));
            bar.Controls.Add(follow);
            bar.Controls.Add(Ui.Button("Bash",()=>{
                if(SendCommand(Link.FollowHook))follow.Checked=true;
            }));
        }else{
            bar.Controls.Add(Ui.Button("↑ 增量上传",()=>Upload(Selection(here).Select(x=>x.Path).ToArray()),true));
            bar.Controls.Add(Ui.Button("比较并更新",ReviewOne));
            bar.Controls.Add(Ui.Button("选择目录",()=>{
                using(var d=new FolderBrowserDialog{SelectedPath=local})if(d.ShowDialog()==DialogResult.OK)LocalBrowse(d.SelectedPath);
            }));
        }
        path.Dock=DockStyle.Top;path.KeyDown+=(s,e)=>{
            if(e.KeyCode!=Keys.Enter)return;
            e.SuppressKeyPress=true;Ui.Safe(()=>{if(far)Browse(path.Text,false);else LocalBrowse(path.Text);});
        };
        panel.Controls.Add(list);panel.Controls.Add(path);panel.Controls.Add(bar);
    }
    bool SendCommand(string command){
        if(!Ui.Confirm("请确认终端正处于空白的 Bash 提示符。将发送以下命令及回车。\n\n"+command))return false;
        lower.SelectedTab=consolePage;link.Send(command+"\r");return true;
    }
    static Link.Entry[] Selection(ListView grid){
        var selected=grid.SelectedItems.Cast<ListViewItem>().Select(x=>(Link.Entry)x.Tag).ToArray();
        Gate.Require(selected.Length>0,"请先选择文件。");return selected;
    }
    void OpenSelected(bool far){
        var entry=Selection(far?there:here).First();
        if(entry.Folder){if(far)Browse(entry.Path,false);else LocalBrowse(entry.Path);}
        else if(far)Edit();
    }
    static List<Link.Entry> LocalList(string folder){
        return new DirectoryInfo(Gate.Local(folder)).EnumerateFileSystemInfos()
            .Where(x=>(x.Attributes&(FileAttributes.ReparsePoint|FileAttributes.Offline))==0).Take(5000)
            .Select(x=>new Link.Entry{Name=x.Name,Path=x.FullName,Folder=x is DirectoryInfo,Time=x.LastWriteTimeUtc,Size=(x as FileInfo)?.Length??0})
            .OrderByDescending(x=>x.Folder).ThenBy(x=>x.Name,StringComparer.OrdinalIgnoreCase).ToList();
    }
    static void Fill(ListView grid,List<Link.Entry> values){
        grid.BeginUpdate();
        try{
            grid.Items.Clear();grid.Items.AddRange(values.Select(x=>new ListViewItem(new[]{
                x.Folder?"▸  "+x.Name:x.Name,x.Folder?"":x.Size.ToString("N0"),x.Time.ToLocalTime().ToString("yyyy-MM-dd HH:mm:ss")
            }){Tag=x,ToolTipText=x.Path,ForeColor=x.Folder?Ui.Blue:Ui.Ink}).ToArray());
        }finally{grid.EndUpdate();}
    }
    void LocalBrowse(string path){
        Work("读取本机目录",t=>LocalList(path),v=>{local=localPath.Text=Gate.Local(path);Fill(here,v);});
    }
    void Browse(string path,bool both,bool notifyHost=false){
        path=Gate.Dir(path);
        Work("读取目录",t=>(far:link.List(path,t),near:both?LocalList(local):null),r=>{
            if(both){localPath.Text=local;Fill(here,r.near);}
            remote=remotePath.Text=path;Fill(there,r.far);RefreshHistory();
            if(notifyHost)NotifyPath();
            status.Text=Profile.Account+"    ·    "+path+"    ·    "+r.far.Count+" 项"+(DockNotify!=null?"    ·    切换 Shell 目录请点「终端 cd」":"（最多 5000 项，不跟随链接）");
        });
    }
    Action<string> Progress(){
        long last=0;var progress=new Progress<string>(s=>{if(busy&&!ended)status.Text=s;});
        return s=>{long now=DateTime.UtcNow.Ticks;if(now-last>TimeSpan.TicksPerMillisecond*200){last=now;((IProgress<string>)progress).Report(s);}};
    }
    void Upload(string[] paths){
        Gate.Require(paths.Length>0 && paths.Length<=5000,"请选择 1 至 5000 项。");
        var folder=remote;
        if(!Ui.Confirm("向 "+Profile.Account+" 上传 "+paths.Length+" 项至\n"+folder+"\n\n"+String.Join("\n",paths.Take(5))+
            "\n\n目录会递归上传，请检查是否含敏感文件。仅补充缺失文件，跳过同名冲突。"))return;
        var progress=Progress();
        Work("增量上传",t=>(info:link.UploadBatch(paths,folder,t,progress),items:link.List(folder,t)),r=>{Fill(there,r.items);status.Text=r.info;});
    }
    void ReviewOne(){
        var items=Selection(here);Gate.Require(items.Length==1&&!items[0].Folder,"请选中一个本机文件。");
        string folder=remote;
        Work("比较文件",t=>link.CompareOne(items[0].Path,folder,t),review=>{
            var old=review.Previous;
            if(old.Hash==review.Hash){status.Text="两份文件 SHA-256 相同，未传输。";return;}
            if(!Ui.Confirm("替换远端同名文件？请核对路径和 SHA-256（Base64）。\n\n"+Profile.Account+
                "\n"+old.Path+"  ·  "+old.Size+" 字节\n"+old.Hash+
                "\n\n本机  "+review.Source+"  ·  "+review.Length+" 字节\n"+review.Hash+
                "\n\n文件将以新文件替换，扩展属性及硬链接可能变化。"))return;
            BeginInvoke((Action)(()=>{
                if(ended || remote!=folder)return;
                Work("更新文件",t=>{link.UpdateOne(review,t);return link.List(folder,t);},list=>{Fill(there,list);status.Text="已验证并更新 "+old.Path;});
            }));
        });
    }
    void Download(){
        var paths=Selection(there);
        Gate.Require(paths.All(x=>!x.Folder),"请选择普通文件。下载不会递归读取服务器目录。");
        if(!Ui.Confirm("下载 "+paths.Length+" 个文件到\n"+local+"\n已有同名项时停止，不自动打开文件。"))return;
        var progress=Progress();
        Work("下载",t=>{
            foreach(var item in paths)link.Download(item.Path,local,t,n=>progress(item.Name+"  ·  "+n/1024+" KiB"));
            return LocalList(local);
        },r=>{Fill(here,r);status.Text="已下载 "+paths.Length+" 个文件。";});
    }
}
