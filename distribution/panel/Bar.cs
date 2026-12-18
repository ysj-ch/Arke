using System;
using System.Drawing;
using System.Linq;
using System.Windows.Forms;
using System.Collections.Generic;

internal sealed partial class PanelHost {
    readonly TabControl tabs=new TabControl{Dock=DockStyle.Fill,Padding=new Point(11,5),DrawMode=TabDrawMode.OwnerDrawFixed,HotTrack=true};
    readonly ToolStrip bar=new ToolStrip{Dock=DockStyle.Top,GripStyle=ToolStripGripStyle.Hidden,Padding=new Padding(4,3,4,3),AutoSize=true,CanOverflow=true};
    readonly ToolStripDropDownButton layoutButton=new ToolStripDropDownButton("底部");
    readonly Label status=new Label{Dock=DockStyle.Bottom,Height=24,AutoEllipsis=true,TextAlign=ContentAlignment.MiddleLeft,Padding=new Padding(9,0,4,0)};
    readonly Panel edge=new Panel();
    readonly Label blank=new Label{Dock=DockStyle.Fill,TextAlign=ContentAlignment.MiddleCenter,
        Text="选择「新建」打开命令行，或从「工具」选择当前目录的操作。\n\nAlt + F12   显示或收起面板"};
    readonly ToolStripDropDownButton paths=new ToolStripDropDownButton("联动");
    readonly ToolStripDropDownButton terminal=new ToolStripDropDownButton("＋ 新建");
    readonly ToolStripDropDownButton toolbox=new ToolStripDropDownButton("工具");
    readonly ToolStripLabel grip=new ToolStripLabel("⠿  终端") {AutoSize=false,Width=64,Height=26};
    readonly string[] syncNames={"独立","跟随目录","双向联动"};
    bool painted;
    Color Surface=>dark?Color.FromArgb(35,38,45):Color.FromArgb(248,249,252);
    Color Ink=>dark?Color.FromArgb(229,233,241):Color.FromArgb(38,47,62);
    Color Accent=>dark?Color.FromArgb(126,192,255):Color.FromArgb(20,93,177);
    Color Line=>dark?Color.FromArgb(60,68,81):Color.FromArgb(223,229,237);
    internal void Status(string text){if(!ending&&!IsDisposed)status.Text=text??"";}
    internal void Safe(Action action){
        try{if(!ending)action();}catch(Exception e){Status(e.GetBaseException().Message);}
    }
    static bool Confirm(string text)=>MessageBox.Show(Form.ActiveForm,text,"Arke",MessageBoxButtons.OKCancel,MessageBoxIcon.Question,MessageBoxDefaultButton.Button2)==DialogResult.OK;
    ToolStripButton Btn(string caption,Action callback,string tip=null){
        var b=new ToolStripButton(caption){DisplayStyle=ToolStripItemDisplayStyle.Text,ToolTipText=tip??caption};
        b.Click+=(s,e)=>Safe(callback);bar.Items.Add(b);return b;
    }
    ToolStripMenuItem Item(ToolStripDropDownButton parent,string title,Action invoke,bool enabled=true){
        var item=new ToolStripMenuItem(title){Enabled=enabled};parent.DropDownItems.Add(item);
        item.Click+=(s,e)=>Safe(invoke);return item;
    }
    void BuildBar(){
        bar.Font=Font;bar.Renderer=new Flat(this);
        bar.Items.Add(grip);
        grip.ToolTipText="拖到右边、底边或拖出窗口";
        grip.MouseDown+=(s,e)=>StartDrag(bar,false,e);
        bar.MouseMove+=(s,e)=>{if(moving)Drag();};
        bar.MouseUp+=(s,e)=>FinishDrag(bar);
        bar.MouseCaptureChanged+=(s,e)=>{if(!bar.Capture && moving)FinishDrag(bar);};
        edge.MouseDown+=(s,e)=>StartDrag(edge,true,e);edge.MouseMove+=(s,e)=>{if(resizing)Drag();};
        edge.MouseUp+=(s,e)=>FinishDrag(edge);edge.MouseCaptureChanged+=(s,e)=>{if(!edge.Capture && resizing)FinishDrag(edge);};
        bar.Items.Add(terminal);
        bool can=PanelPolicy.Enabled("commands",true);
        Item(terminal,"Windows PowerShell",()=>NewShell("powershell",CurrentLocal()),can);
        Item(terminal,"命令提示符  ·  CMD",()=>NewShell("cmd",CurrentLocal()),can);
        Item(terminal,"WSL",()=>NewShell("wsl",current?.Wsl==true?current.path:CurrentLocal()),can);
        Item(terminal,"SSH  ·  服务器收藏",()=>Remote(current?.kind=="sftp"?current:null),PanelPolicy.Enabled("remote",true));
        Item(terminal,"串口终端",Serial,PanelPolicy.Enabled("serial"));
        Item(terminal,"外部 PowerShell",()=>{PanelPolicy.Demand("commands",true);Tools.Launch(Link.Executable("powershell"),"-NoProfile -NoExit",CurrentLocal());},can);
        Item(terminal,"组件与网络设置…",OpenSettings);
        bar.Items.Add(toolbox);
        for(int i=0;i<=8;i++){
            string key=Catalog.Keys[i];
            if(PanelPolicy.Enabled(key,key=="external"))Item(toolbox,Catalog.Labels[i].Split('·')[0].Trim(),()=>OpenTool(key,new Packet()));
        }
        Item(toolbox,"本机资源",Resources);
        Item(toolbox,"独立工具箱",()=>Tools.Launch(System.IO.Path.Combine(Tools.Base,"ArkeTools.exe"),"--open "+Tools.Quote(CurrentLocal()),Tools.Base));
        if(PanelPolicy.Enabled("remote",true))Btn("SSH",()=>Remote(current?.kind=="sftp"?current:null),"连接服务器");
        if(PanelPolicy.Enabled("commands"))Btn("历史",()=>Open(new Packet{action="commands",location=current}),"当前目录历史 · Ctrl+Shift+H");
        bar.Items.Add(paths);
        for(int i=0;i<syncNames.Length;i++){
            int id=i;Item(paths,syncNames[i],()=>{settings.follow=id;Save();SyncState();settle=DateTime.UtcNow;});
        }
        Item(paths,"定位当前终端目录",()=>RevealFolder());
        bar.Items.Add(layoutButton);
        Item(layoutButton,"退出面板进程",()=>{
            if(tabs.TabCount==0||Confirm("结束此窗口的所有终端和任务？可用 Alt + F12 重开面板。"))Quit();
        });
        Item(layoutButton,"停靠底部",()=>LayoutTo("bottom"));
        Item(layoutButton,"停靠右侧",()=>LayoutTo("right"));
        Item(layoutButton,"独立窗口",()=>LayoutTo("float"));
        Item(layoutButton,"展开 / 还原",()=>LayoutTo("max"));
        layoutButton.DropDownItems.Add(new ToolStripSeparator());
        Item(layoutButton,"增大字号",()=>ChangeFont(1));
        Item(layoutButton,"减小字号",()=>ChangeFont(-1));
        var esc=Item(layoutButton,"Esc 返回文件区",()=>{settings.escape=!settings.escape;Save();StyleSessions();});
        esc.Checked=settings.escape;esc.Click+=(s,e)=>esc.Checked=settings.escape;
        Btn("×",()=>Drop(tabs.SelectedTab,false),"关闭当前会话").Alignment=ToolStripItemAlignment.Right;
        Btn("—",()=>Collapse(),"收起并保留任务 · Alt+F12").Alignment=ToolStripItemAlignment.Right;
        Btn("□",()=>LayoutTo("max"),"展开 / 还原").Alignment=ToolStripItemAlignment.Right;
        tabs.DrawItem+=(s,e)=>{
            if(e.Index<0||e.Index>=tabs.TabCount)return;
            var box=e.Bounds;bool active=tabs.SelectedIndex==e.Index;
            using(var brush=new SolidBrush(active?(dark?Color.FromArgb(45,60,79):Color.FromArgb(231,241,255)):Surface))
                e.Graphics.FillRectangle(brush,box);
            if(active)using(var pen=new Pen(Accent,2))e.Graphics.DrawLine(pen,box.Left,box.Bottom-1,box.Right,box.Bottom-1);
            TextRenderer.DrawText(e.Graphics,tabs.TabPages[e.Index].Text,Font,box,active?Accent:Ink,
                TextFormatFlags.NoPrefix|TextFormatFlags.EndEllipsis|TextFormatFlags.HorizontalCenter|TextFormatFlags.VerticalCenter);
        };
        tabs.SelectedIndexChanged+=(s,e)=>{if(!ending)Safe(()=>{UpdateStatus();FocusSession();SyncState();});};
        tabs.MouseDoubleClick+=(s,e)=>LayoutTo("max");
        tabs.Visible=false;
        Controls.Add(tabs);Controls.Add(blank);Controls.Add(status);Controls.Add(bar);Controls.Add(edge);
        UpdateEdge();ApplyTheme(false);SyncState();
    }
    void SyncState(){
        paths.Text=syncNames[settings.follow];
        for(int i=0;i<3;i++)((ToolStripMenuItem)paths.DropDownItems[i]).Checked=i==settings.follow;
        foreach(TabPage page in tabs.TabPages)RemoteCall(page,"Sync",settings.follow);
    }
    void ChangeFont(int delta){settings.font=LayoutChoice.Clamp(settings.font+delta,10,30);Save();StyleSessions();}
    void ApplyTheme(bool value){
        if(painted&&dark==value)return;
        painted=true;dark=value;
        BackColor=bar.BackColor=blank.BackColor=status.BackColor=Surface;
        ForeColor=bar.ForeColor=blank.ForeColor=Ink;edge.BackColor=Line;status.ForeColor=Accent;
        foreach(ToolStripItem it in bar.Items){
            it.ForeColor=it==grip?Accent:Ink;
            if(it is ToolStripDropDownButton dropdown){
                dropdown.DropDown.BackColor=Surface;dropdown.DropDown.ForeColor=Ink;
                foreach(ToolStripItem opt in dropdown.DropDownItems){opt.BackColor=Surface;opt.ForeColor=Ink;}
            }
        }
        StyleSessions();tabs.Invalidate();bar.Invalidate();
    }
    void StyleSessions(){
        foreach(TabPage page in tabs.TabPages){
            page.BackColor=Surface;
            var term=page.Controls.OfType<Terminal>().FirstOrDefault();
            if(term!=null){term.Theme(dark,settings.font);term.EscapeToHost(settings.escape);}
            RemoteCall(page,"Style",dark,settings.font,settings.escape);
            foreach(var child in page.Controls.OfType<Form>())Tint(child);
        }
    }
    void Tint(Control control){
        if(control is TextBox || control is ListView || control is ComboBox){
            control.BackColor=dark?Color.FromArgb(28,32,39):Color.White;control.ForeColor=Ink;
        }else if(control is Button b){
            b.BackColor=Surface;b.ForeColor=Accent;b.FlatStyle=FlatStyle.Flat;b.FlatAppearance.BorderColor=Line;
        }else{control.BackColor=Surface;control.ForeColor=Ink;}
        foreach(Control child in control.Controls)Tint(child);
    }
    sealed class Flat:ToolStripProfessionalRenderer{
        readonly PanelHost host;
        internal Flat(PanelHost owner){host=owner;RoundedEdges=false;}
        protected override void OnRenderToolStripBorder(ToolStripRenderEventArgs e){
            using(var p=new Pen(host.Line))e.Graphics.DrawLine(p,0,e.ToolStrip.Height-1,e.ToolStrip.Width,e.ToolStrip.Height-1);
        }
        protected override void OnRenderToolStripBackground(ToolStripRenderEventArgs e)=>e.Graphics.Clear(host.Surface);
        void Highlight(ToolStripItemRenderEventArgs e){
            if(!e.Item.Selected)return;
            using(var brush=new SolidBrush(host.Line))e.Graphics.FillRectangle(brush,new Rectangle(Point.Empty,e.Item.Size));
        }
        protected override void OnRenderDropDownButtonBackground(ToolStripItemRenderEventArgs e)=>Highlight(e);
        protected override void OnRenderButtonBackground(ToolStripItemRenderEventArgs e)=>Highlight(e);
        protected override void OnRenderMenuItemBackground(ToolStripItemRenderEventArgs e)=>Highlight(e);
        protected override void OnRenderArrow(ToolStripArrowRenderEventArgs e){e.ArrowColor=host.Ink;base.OnRenderArrow(e);}
    }
}
