using System;
using System.Collections.Generic;
using System.Drawing;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;

internal sealed partial class Tools {
    readonly string dir;
    readonly string[] selected;
    readonly List<string> pages=new List<string>();
    readonly ListBox nav=new ListBox{Dock=DockStyle.Fill,IntegralHeight=false,BorderStyle=BorderStyle.None,
        BackColor=Color.FromArgb(239,244,251),ForeColor=Color.FromArgb(31,51,82),DrawMode=DrawMode.OwnerDrawFixed,ItemHeight=43};
    readonly FlowLayoutPanel actions=new FlowLayoutPanel{Dock=DockStyle.Fill,AutoSize=true,WrapContents=true,Padding=new Padding(0,3,0,4)};
    readonly Label help=new Label{Dock=DockStyle.Fill,AutoEllipsis=true,ForeColor=Color.FromArgb(67,85,106),TextAlign=ContentAlignment.MiddleLeft};
    readonly Label status=new Label{Dock=DockStyle.Fill,AutoEllipsis=true,TextAlign=ContentAlignment.MiddleLeft};
    readonly ListView rows=new ListView{Dock=DockStyle.Fill,View=View.Details,FullRowSelect=true,HideSelection=false,
        MultiSelect=false,BorderStyle=BorderStyle.FixedSingle,ShowItemToolTips=true};
    readonly TextBox output=new TextBox{Dock=DockStyle.Fill,Multiline=true,ReadOnly=true,ScrollBars=ScrollBars.Both,
        WordWrap=false,MaxLength=1048576,Font=new Font("Consolas",10),BackColor=Color.FromArgb(247,249,252),BorderStyle=BorderStyle.FixedSingle};
    readonly Button stop=new Button{Text="停止",Enabled=false,Dock=DockStyle.Fill};
    readonly SplitContainer body=new SplitContainer{Orientation=Orientation.Horizontal,Dock=DockStyle.Fill};
    CancellationTokenSource running;
    Action<Row> activate;
    internal Tools(string cwd,string[] items,bool history) {
        dir=cwd;selected=items;
        Text="Arke   /   本地工具箱";
        Font=new Font("Microsoft YaHei UI",10);BackColor=Color.White;
        ClientSize=new Size(1120,700);MinimumSize=new Size(940,620);
        AutoScaleMode=AutoScaleMode.Dpi;StartPosition=FormStartPosition.CenterScreen;
        var frame=new TableLayoutPanel{Dock=DockStyle.Fill,ColumnCount=2,RowCount=2,Margin=Padding.Empty};
        frame.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute,170));frame.ColumnStyles.Add(new ColumnStyle(SizeType.Percent,100));
        frame.RowStyles.Add(new RowStyle(SizeType.Absolute,68));frame.RowStyles.Add(new RowStyle(SizeType.Percent,100));
        var logo=new Label{Text="   Arke   /   工具",Font=new Font(Font,FontStyle.Bold),Dock=DockStyle.Fill,TextAlign=ContentAlignment.MiddleLeft,
            BackColor=Color.FromArgb(26,56,103),ForeColor=Color.White,Margin=Padding.Empty};
        var title=new TextBox{TabStop=false,ReadOnly=true,BorderStyle=BorderStyle.None,BackColor=Color.White,Text=dir,Anchor=AnchorStyles.Left|AnchorStyles.Right,Margin=new Padding(22,0,18,0),Font=new Font(Font.FontFamily,12)};
        nav.Margin=Padding.Empty;
        nav.DrawItem+=(s,e)=>{
            if(e.Index<0)return;
            bool on=(e.State&DrawItemState.Selected)!=0;
            using(var brush=new SolidBrush(on?Color.FromArgb(213,229,252):nav.BackColor))e.Graphics.FillRectangle(brush,e.Bounds);
            var rc=e.Bounds;rc.X+=17;rc.Width-=20;
            TextRenderer.DrawText(e.Graphics,nav.Items[e.Index].ToString(),e.Font,rc,on?Color.FromArgb(12,78,169):nav.ForeColor,TextFormatFlags.Left|TextFormatFlags.VerticalCenter|TextFormatFlags.EndEllipsis);
        };
        frame.Controls.Add(logo,0,0);frame.Controls.Add(title,1,0);frame.Controls.Add(nav,0,1);
        var pane=new TableLayoutPanel{Dock=DockStyle.Fill,ColumnCount=1,RowCount=4,Padding=new Padding(15,0,15,12)};
        pane.ColumnStyles.Add(new ColumnStyle(SizeType.Percent,100));
        pane.RowStyles.Add(new RowStyle(SizeType.Absolute,48));pane.RowStyles.Add(new RowStyle(SizeType.AutoSize));
        pane.RowStyles.Add(new RowStyle(SizeType.Percent,100));pane.RowStyles.Add(new RowStyle(SizeType.Absolute,43));
        rows.Columns.Add("项目",260);rows.Columns.Add("详情 / 位置",600);
        rows.Resize+=(s,e)=>{rows.Columns[1].Width=Math.Max(300,rows.ClientSize.Width-rows.Columns[0].Width-22);};
        rows.DoubleClick+=(s,e)=>Safe(()=>{if(activate!=null)activate(Pick());else Locate(Pick());});
        var menu=new ContextMenuStrip();
        menu.Items.Add("复制此行",null,(s,e)=>Safe(()=>{var r=Pick();Clipboard.SetText(r.A+"\t"+r.B);}));
        menu.Items.Add("在 Arke 中定位",null,(s,e)=>Safe(()=>Locate(Pick())));
        rows.ContextMenuStrip=menu;
        body.Panel1.Controls.Add(rows);body.Panel2.Controls.Add(output);body.Panel2Collapsed=true;
        var foot=new TableLayoutPanel{ColumnCount=2,RowCount=1,Dock=DockStyle.Fill};
        foot.ColumnStyles.Add(new ColumnStyle(SizeType.Percent,100));foot.ColumnStyles.Add(new ColumnStyle(SizeType.Absolute,85));
        foot.Controls.Add(status,0,0);foot.Controls.Add(stop,1,0);
        stop.Click+=(s,e)=>{if(running!=null)running.Cancel();};
        pane.Controls.Add(help,0,0);pane.Controls.Add(actions,0,1);pane.Controls.Add(body,0,2);pane.Controls.Add(foot,0,3);
        frame.Controls.Add(pane,1,1);Controls.Add(frame);
        FormClosing+=(s,e)=>{if(running!=null){running.Cancel();e.Cancel=true;status.Text="正在停止，请稍后关闭。";}};
        for(int i=0;i<Catalog.Keys.Length;i++)if(IsEnabled(Catalog.Keys[i])) {
            pages.Add(Catalog.Keys[i]);nav.Items.Add(Catalog.Labels[i].Split('·')[0].Trim());
        }
        Check(pages.Count>0,"当前模式下没有启用的工具。请到「集成 → 网络与隐私」选择组件。");
        nav.SelectedIndexChanged+=(s,e)=>Safe(Page);
        int index=pages.IndexOf(history?"commands":items.Length>0 && File.Exists(items[0])?"files":"search");
        nav.SelectedIndex=Math.Max(0,index);
        Shown+=(s,e)=>{title.Select(0,0);var input=actions.Controls.OfType<TextBox>().LastOrDefault(x=>x.AccessibleName=="PowerShell 命令");
            if(input!=null)input.Focus();else if(actions.Controls.Count>0)actions.Controls[0].Focus();};
        if(history && index<0)status.Text="目录命令组件未启用，可在集成设置中开启。";
    }
    void Page(){
        while(actions.Controls.Count>0)actions.Controls[0].Dispose();
        activate=null;ShowReport(new Report("已选择 "+selected.Length+" 项（最多带入 32 项）"));
        switch(pages[nav.SelectedIndex]){
            case "search":SearchPage();break;
            case "files":FilesPage();break;
            case "preview":PreviewPage();break;
            case "disk":DiskPage();break;
            case "projects":ProjectsPage();break;
            case "sync":SyncPage();break;
            case "commands":CommandsPage();break;
            case "workspaces":WorkspacePage();break;
            case "external":ExternalPage();break;
            case "ssh":SshPage();break;
            case "remote":OptionalPage(true);break;
            case "serial":OptionalPage(false);break;
        }
    }
    void Safe(Action work) {try{work();}catch(Exception e){status.Text=e.Message;}}
    bool Confirm(string text){return MessageBox.Show(this,text,"Arke · 请确认",MessageBoxButtons.OKCancel,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)==DialogResult.OK;}
    TextBox Input(int width,string value){
        var t=new TextBox{Width=width,Text=value,Margin=new Padding(3,7,6,3)};
        actions.Controls.Add(t);return t;
    }
    ComboBox Choice(params string[] choices){
        var c=new ComboBox{Width=148,DropDownStyle=ComboBoxStyle.DropDownList,Margin=new Padding(3,6,5,3)};
        c.Items.AddRange(choices);c.SelectedIndex=0;actions.Controls.Add(c);return c;
    }
    Button ActionButton(string name,Action handler,bool primary=false) {
        var button=new Button{Text=name,AutoSize=true,MinimumSize=new Size(79,34),FlatStyle=FlatStyle.Flat,
            ForeColor=primary?Color.White:Color.FromArgb(25,67,127),BackColor=primary?Color.FromArgb(23,88,176):Color.White};
        button.FlatAppearance.BorderColor=primary?button.BackColor:Color.FromArgb(197,211,229);
        button.Click+=(s,e)=>Safe(handler);
        actions.Controls.Add(button);return button;
    }
    void Break(Control c){actions.SetFlowBreak(c,true);}
    Row Pick(){Check(rows.SelectedItems.Count>0,"请先选择一行。");return (Row)rows.SelectedItems[0].Tag;}
    void Locate(Row row) {
        Check(row.Path!=null,"此行没有文件位置。");
        string p=Local(row.Path);
        Launch(Path.Combine(Base,"arke.exe"),Quote(p),Base);
    }
    void ShowReport(Report result){
        rows.BeginUpdate();
        try{
            rows.Items.Clear();
            foreach(var row in result.Rows){
                var item=new ListViewItem(new[]{row.A,row.B}){Tag=row,ToolTipText=row.B};
                rows.Items.Add(item);
            }
        }finally{rows.EndUpdate();}
        status.Text=result.Info;
        body.Panel1Collapsed=false;body.Panel2Collapsed=String.IsNullOrEmpty(result.Details);
        if(!body.Panel2Collapsed){
            body.Panel1Collapsed=result.Rows.Count==0;
            if(!body.Panel1Collapsed && body.Height>90)body.SplitterDistance=body.Height/2;
        }
        output.Text=result.Details.Replace("\r\n","\n").Replace("\n","\r\n").Replace('\0','·');
    }
    async void Work(Func<CancellationToken,Report> fn,Action<Report> done=null) {
        if(running!=null)return;
        running=new CancellationTokenSource();var token=running.Token;
        actions.Enabled=nav.Enabled=body.Enabled=false;stop.Enabled=true;status.Text="处理中…";
        try {
            var result=await Task.Run(()=>fn(token));
            token.ThrowIfCancellationRequested();
            ShowReport(result);
            if(done!=null)done(result);
        }catch(OperationCanceledException){status.Text="已停止。已完成的文件操作会保留。";}
        catch(Exception e){status.Text=e.Message;}
        finally{running.Dispose();running=null;stop.Enabled=false;actions.Enabled=nav.Enabled=body.Enabled=true;}
    }
    string[] FilesOnly(){
        var files=selected.Where(File.Exists).ToArray();
        Check(files.Length>0,"请先在 Arke 中选中文件，再打开工具箱。");return files;
    }
}
