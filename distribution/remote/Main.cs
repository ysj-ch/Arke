using System;
using System.Collections.Generic;
using System.IO;
using System.Drawing;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;

internal static class Ui {
    internal static readonly Color Blue=Color.FromArgb(24,85,165);
    internal static readonly Color Ink=Color.FromArgb(27,51,79);
    internal static readonly Font Font=new Font("Microsoft YaHei UI",10);
    internal static Button Button(string name,Action action,bool primary=false){
        var b=new Button{Text=name,AutoSize=true,AutoSizeMode=AutoSizeMode.GrowAndShrink,
            Padding=new Padding(6,2,6,2),FlatStyle=FlatStyle.Flat,Cursor=Cursors.Hand,
            ForeColor=primary?Color.White:Ink,BackColor=primary?Blue:Color.White};
        b.FlatAppearance.BorderColor=primary?Blue:Color.FromArgb(201,214,231);
        b.Click+=(s,e)=>Safe(action);return b;
    }
    internal static void Safe(Action action){try{action();}catch(Exception ex){Alert(ex.Message);}}
    internal static void Alert(string text)=>MessageBox.Show(text,"Arke 远程工作台",MessageBoxButtons.OK,MessageBoxIcon.Information);
    internal static bool Confirm(string text)=>MessageBox.Show(text,"Arke · 请确认",MessageBoxButtons.OKCancel,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)==DialogResult.OK;
    internal static FlowLayoutPanel Bar()=>new FlowLayoutPanel{Dock=DockStyle.Top,AutoSize=true,WrapContents=true,Padding=new Padding(3)};
    internal static Label Text(string name)=>new Label{Text=name,AutoSize=true,Padding=new Padding(4,8,4,5),ForeColor=Ink};
    internal static TextBox Input(int width,string value="")=>new TextBox{Width=width,Text=value,Margin=new Padding(4,7,4,4)};
    internal static Form Window(string title,int w,int h)=>new Form{Text=title,ClientSize=new Size(w,h),Font=Font,
        BackColor=Color.White,ForeColor=Ink,StartPosition=FormStartPosition.CenterParent,AutoScaleMode=AutoScaleMode.Dpi};
}

internal sealed class Login : IDisposable {
    internal readonly Form Box=Ui.Window("SSH 与 SFTP   /   连接服务器",775,475);
    readonly TextBox host=Ui.Input(286),port=Ui.Input(86,"22"),name=Ui.Input(270),user=Ui.Input(270),
        path=Ui.Input(300),key=Ui.Input(265),secret=Ui.Input(300);
    readonly ListBox saved=new ListBox{Dock=DockStyle.Fill,IntegralHeight=false,BorderStyle=BorderStyle.None,
        BackColor=Color.FromArgb(238,244,251),HorizontalScrollbar=true};
    internal Profile Value;
    internal string Key=>key.Text;
    internal string TakePassword(){var result=secret.Text;secret.Clear();return result;}
    Profile Fields(){
        Gate.Require(int.TryParse(port.Text,out int number),"请填写有效端口。");
        return new Profile{Name=name.Text.Trim(),User=user.Text,Host=host.Text,Port=number,Folder=path.Text.Trim()}.Valid();
    }
    void Refresh(){saved.Items.Clear();foreach(var x in Book.Open().Profiles)saved.Items.Add(x);}
    void Load(Profile p){
        name.Text=p.Name;user.Text=p.User;host.Text=p.Host;port.Text=p.Port.ToString();path.Text=p.Folder;secret.Clear();key.Clear();
        secret.Focus();
    }
    internal Login(Profile initial=null){
        Box.MinimizeBox=false;Box.MaximizeBox=false;Box.FormBorderStyle=FormBorderStyle.FixedDialog;
        var left=new Panel{Width=230,Dock=DockStyle.Left,Padding=new Padding(12),BackColor=saved.BackColor};
        var title=Ui.Text("我的服务器");title.AutoSize=false;title.Height=42;title.Dock=DockStyle.Top;
        var del=Ui.Button("移除选中收藏",()=>{
            if(saved.SelectedItem is Profile p && Ui.Confirm("移除收藏 "+p.Name+"？主机指纹将保留。")){
                Book.Open(b=>b.Profiles.RemoveAll(x=>x.Account==p.Account));Refresh();
            }
        });del.Dock=DockStyle.Bottom;
        left.Controls.Add(saved);left.Controls.Add(title);left.Controls.Add(del);
        saved.SelectedIndexChanged+=(s,e)=>{if(saved.SelectedItem is Profile p)Load(p);};
        var main=new Panel{Dock=DockStyle.Fill};Box.Controls.Add(main);Box.Controls.Add(left);
        void Row(string label,TextBox field,int y){
            var l=Ui.Text(label);l.Location=new Point(12,y-4);field.Location=new Point(139,y);main.Controls.Add(l);main.Controls.Add(field);
        }
        Row("收藏名（可选）",name,23);Row("主机 / 端口",host,66);host.Width=240;port.Location=new Point(387,66);main.Controls.Add(port);
        Row("用户名",user,109);Row("起始目录",path,152);Row("私钥（可选）",key,195);
        var browse=Ui.Button("选择",()=>{using(var dialog=new OpenFileDialog{Title="请选择自己的 SSH 私钥"})if(dialog.ShowDialog(Box)==DialogResult.OK)key.Text=Gate.Local(dialog.FileName,false);});
        browse.Location=new Point(410,191);main.Controls.Add(browse);Row("密码 / 密钥口令",secret,238);secret.UseSystemPasswordChar=true;
        var tip=Ui.Text("不保存密码、私钥或口令。首次连接请通过可信渠道核对指纹。\n每次连接会建立 SSH 和 SFTP 两条会话。");tip.Location=new Point(16,274);main.Controls.Add(tip);
        var row=Ui.Bar();row.Dock=DockStyle.Bottom;row.Padding=new Padding(14,3,8,16);
        var connect=Ui.Button("连接",()=>{
            Gate.Demand();Value=Fields();
            if(Key.Length>0)Gate.Local(Key,false);
            Gate.Require(secret.Text.Length>0 || Key.Length>0,"请填写密码或选择私钥。");
            Box.DialogResult=DialogResult.OK;
        },true);
        row.Controls.AddRange(new Control[]{connect,Ui.Button("保存收藏",()=>{
            var p=Fields();Book.Open(b=>{b.Profiles.RemoveAll(x=>x.Account==p.Account);b.Profiles.Insert(0,p);});Refresh();
        }),Ui.Button("查看指纹",()=>{
            var p=Fields();if(!Book.Open().Pins.TryGetValue(p.Endpoint,out var known)){Ui.Alert("该地址尚未记录指纹。");return;}
            if(Ui.Confirm(p.Endpoint+"\n"+known+"\n\n仅在已核实服务器更换密钥后，才应移除原指纹。确定移除？"))
                Book.Open(b=>{if(b.Pins.TryGetValue(p.Endpoint,out var current)&&known==current)b.Pins.Remove(p.Endpoint);});
        }),Ui.Button("取消",()=>Box.DialogResult=DialogResult.Cancel)});
        Box.AcceptButton=connect;main.Controls.Add(row);Refresh();if(initial!=null)Load(initial);
    }
    public void Dispose(){secret.Clear();Box.Dispose();}
}

internal sealed class RemoteWindow : Form {
    readonly TabControl tabs=new TabControl{Dock=DockStyle.Fill,Padding=new Point(16,7)};
    readonly string local;
    readonly System.Windows.Forms.Timer watch=new System.Windows.Forms.Timer{Interval=1200};
    readonly Label blank=new Label{Dock=DockStyle.Fill,TextAlign=ContentAlignment.MiddleCenter,ForeColor=Ui.Ink,
        Text="选择「新建连接」开始使用 SSH 终端和 SFTP 文件管理。\n\n打开工作台不会自动连接任何服务器。"};
    internal RemoteWindow(string root){
        local=Gate.Local(root);Text="Arke    /    远程工作台";Font=Ui.Font;BackColor=Color.White;ClientSize=new Size(1280,820);
        MinimumSize=new Size(1020,695);StartPosition=FormStartPosition.CenterScreen;AutoScaleMode=AutoScaleMode.Dpi;
        var top=Ui.Bar();top.Padding=new Padding(8,6,8,6);
        top.Controls.AddRange(new Control[]{Ui.Button("＋  新建连接",()=>New(null),true),
            Ui.Button("重新连接",()=>{var p=Selected();New(p);}),Ui.Button("断开",()=>Selected().Disconnect()),
            Ui.Button("关闭标签",()=>ClosePage(Selected())),Ui.Text("手动连接    /    SSH + SFTP    ·    每个标签独立登录")});
        Controls.Add(tabs);Controls.Add(blank);Controls.Add(top);tabs.Visible=false;
        FormClosing+=(s,e)=>{
            if(tabs.TabPages.Cast<TabPage>().OfType<Desk>().Any(d=>d.Active) && !Ui.Confirm("断开所有连接并关闭工作台？未完成的传输会停止。")){e.Cancel=true;return;}
            foreach(Desk p in tabs.TabPages)p.End();
        };
        watch.Tick+=(s,e)=>{
            if(!Gate.Allowed()){
                watch.Stop();foreach(Desk p in tabs.TabPages)p.End();Close();
            }
        };watch.Start();
    }
    Desk Selected()=>tabs.SelectedTab as Desk ?? throw new InvalidOperationException("请先新建连接。");
    void ClosePage(Desk p){
        if(p.Active&&!Ui.Confirm("关闭此连接？正在执行的操作将停止。"))return;
        p.End();tabs.TabPages.Remove(p);p.Dispose();blank.Visible=tabs.TabCount==0;tabs.Visible=!blank.Visible;
    }
    void New(Desk prior){
        Gate.Demand();Gate.Require(tabs.TabCount<8||prior!=null,"最多同时打开 8 个远程标签。");
        using(var login=new Login(prior?.Profile)){
            if(login.Box.ShowDialog(this)!=DialogResult.OK)return;
            if(prior!=null){ClosePage(prior);if(!prior.IsDisposed)return;}
            var page=new Desk(login.Value,local);
            tabs.TabPages.Add(page);blank.Visible=false;tabs.Visible=true;tabs.SelectedTab=page;
            page.Start(login.TakePassword(),login.Key);
        }
    }
    protected override void Dispose(bool disposing){if(disposing)watch.Dispose();base.Dispose(disposing);}
}
internal static class Program {
    [STAThread] static int Main(string[] args){
        Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
        Application.ThreadException+=(s,e)=>Ui.Alert(e.Exception.Message);
        try{
            if(!Gate.Allowed())return 3;
            if(args.Length!=1)return 2;
            using(var window=new RemoteWindow(args[0]))Application.Run(window);
            return 0;
        }catch(Exception e){Ui.Alert(e.Message);return 1;}
    }
}
