using System;
using System.IO;
using System.IO.Ports;
using System.Text;
using System.Linq;
using System.Drawing;
using System.Windows.Forms;
using System.Globalization;
using System.Threading.Tasks;
using System.Collections.Concurrent;

internal sealed class SerialDesk : Form {
    readonly ComboBox ports=List(), rate=List(),format=List(),tail=List();
    readonly CheckBox hex=new CheckBox{Text="HEX",AutoSize=true},stamp=new CheckBox{Text="时间戳",Checked=true,AutoSize=true};
    readonly TextBox view=new TextBox{Multiline=true,Dock=DockStyle.Fill,ReadOnly=true,WordWrap=false,ScrollBars=ScrollBars.Both,
        BackColor=Color.FromArgb(16,27,44),ForeColor=Color.FromArgb(230,240,250),Font=new Font("Consolas",11)};
    readonly TextBox input=new TextBox{Width=430,MaxLength=4096};
    readonly Label state=new Label{Dock=DockStyle.Bottom,Height=32,Text="选择设备后点击打开。没有自动连接。"};
    readonly Button open=new Button{Text="打开",AutoSize=true},logButton=new Button{Text="开始日志",AutoSize=true};
    readonly Timer timer=new Timer{Interval=75};
    readonly Decoder utf8=Encoding.UTF8.GetDecoder();
    SerialPort port;
    StreamWriter log;
    volatile string fault;
    volatile bool stopped;
    bool changing,sending;
    readonly ConcurrentQueue<byte[]> chunks=new ConcurrentQueue<byte[]>();
    int buffered;
    static ComboBox List(){return new ComboBox{Width=118,DropDownStyle=ComboBoxStyle.DropDownList};}
    internal static bool Allowed(){
        try{
            string root=Directory.GetParent(Path.GetDirectoryName(typeof(SerialDesk).Assembly.Location)).FullName;
            return File.ReadAllLines(Path.Combine(root,"network.ini")).Single(x=>x.StartsWith("tools=",StringComparison.Ordinal)).Substring(6).Split(',').Contains("serial");
        }catch(Exception){return false;}
    }
    static Button Btn(string text,Action fn){
        var b=new Button{Text=text,AutoSize=true};b.Click+=(s,e)=>fn();return b;
    }
    internal static byte[] Encode(string value,bool binary,int line){
        if(binary){
            string compact=String.Concat(value.Where(c=>!Char.IsWhiteSpace(c)));
            if(compact.Length==0 || compact.Length%2!=0 || compact.Length>8192)throw new FormatException("请输入成对的 HEX 字节。");
            var bytes=new byte[compact.Length/2];
            for(int i=0;i<bytes.Length;i++)bytes[i]=Byte.Parse(compact.Substring(i*2,2),NumberStyles.AllowHexSpecifier,CultureInfo.InvariantCulture);
            return bytes;
        }
        return Encoding.UTF8.GetBytes(value+new[]{"","\r","\n","\r\n"}[line]);
    }
    internal static string Decode(byte[] bytes,bool binary,Decoder decoder){
        if(binary)return BitConverter.ToString(bytes).Replace('-',' ')+"\r\n";
        var chars=new char[bytes.Length+2];int n=decoder.GetChars(bytes,0,bytes.Length,chars,0,false);
        return new string(chars,0,n).Replace('\0','·');
    }
    internal SerialDesk(){
        Text="Arke   /   串口终端";Font=new Font("Microsoft YaHei UI",10);ClientSize=new Size(990,590);
        MinimumSize=new Size(800,460);BackColor=Color.White;Padding=new Padding(8);StartPosition=FormStartPosition.CenterScreen;
        var top=new FlowLayoutPanel{Dock=DockStyle.Top,AutoSize=true,Padding=new Padding(0,5,0,7)};
        var bottom=new FlowLayoutPanel{Dock=DockStyle.Bottom,AutoSize=true,Padding=new Padding(0,6,0,6)};
        rate.Items.AddRange("1200 2400 4800 9600 19200 38400 57600 115200 230400 460800 921600 1000000 2000000".Split(' '));rate.SelectedIndex=7;
        format.Items.AddRange(new[]{"8N1","8E1","8O1","8N2","7E1"});format.SelectedIndex=0;
        tail.Items.AddRange(new[]{"不追加","CR","LF","CRLF"});tail.SelectedIndex=3;
        Action refresh=()=>{
            if(port!=null||changing)return;
            ports.Items.Clear();ports.Items.AddRange(SerialPort.GetPortNames().OrderBy(x=>x).ToArray());
            if(ports.Items.Count>0)ports.SelectedIndex=0;
        };
        top.Controls.AddRange(new Control[]{ports,Btn("刷新",refresh),rate,format,open,stamp,logButton,Btn("清空",()=>view.Clear())});
        bottom.Controls.AddRange(new Control[]{input,hex,tail,Btn("发送",Send)});
        Controls.Add(view);Controls.Add(top);Controls.Add(state);Controls.Add(bottom);
        open.Click+=(s,e)=>Toggle();logButton.Click+=(s,e)=>ToggleLog();
        hex.CheckedChanged+=(s,e)=>{utf8.Reset();tail.Enabled=!hex.Checked;};
        timer.Tick+=(s,e)=>Flush();timer.Start();refresh();
        FormClosing+=(s,e)=>{
            if(changing){e.Cancel=true;return;}
            if(port!=null){e.Cancel=true;Toggle(true);return;}
            EndLog();
        };
    }
    async void Toggle(bool exit=false){
        if(changing)return;
        changing=true;open.Enabled=false;
        try{
            if(port==null){
                if(!Allowed()||ports.SelectedIndex<0)throw new InvalidOperationException("请先选择一个串口。");
                var mode=format.Text;
                var p=new SerialPort(ports.Text,int.Parse(rate.Text),mode[1]=='N'?Parity.None:mode[1]=='E'?Parity.Even:Parity.Odd,
                    mode[0]-'0',mode[2]=='1'?StopBits.One:StopBits.Two){ReadTimeout=200,WriteTimeout=1200,DtrEnable=false,RtsEnable=false};
                try{await Task.Run(()=>p.Open());}catch{p.Dispose();throw;}
                port=p;stopped=false;fault=null;utf8.Reset();state.Text=p.PortName+"   "+p.BaudRate+"   "+mode;
                reader=Task.Run(()=>ReadLoop(p));
            }else{
                stopped=true;var p=port;port=null;
                try{await Task.Run(()=>p.Dispose());
                    if(reader!=null)await Task.WhenAny(reader,Task.Delay(1200));
                }finally{
                    Flush();EndLog();state.Text=fault??"串口已关闭。";
                }
            }
        }catch(Exception e){state.Text=e.Message;}
        finally{changing=false;open.Enabled=true;ports.Enabled=rate.Enabled=format.Enabled=port==null;open.Text=port==null?"打开":"关闭";}
        if(exit&&port==null)Close();
    }
    Task reader;
    void ReadLoop(SerialPort p){
        var data=new byte[4096];
        while(!stopped && Object.ReferenceEquals(port,p)){
            try{
                int n=p.Read(data,0,data.Length);if(n<=0)continue;
                if(System.Threading.Interlocked.Add(ref buffered,n)>1048576){
                    System.Threading.Interlocked.Add(ref buffered,-n);fault="接收积压超过 1 MiB，已停止。";break;
                }
                var b=new byte[n];Buffer.BlockCopy(data,0,b,0,n);chunks.Enqueue(b);
            }catch(TimeoutException){}catch(Exception e){if(!stopped)fault=e.Message;break;}
        }
    }
    void Flush(){
        byte[] bytes;var text=new StringBuilder();
        while(text.Length<262144 && chunks.TryDequeue(out bytes)){
            System.Threading.Interlocked.Add(ref buffered,-bytes.Length);
            string value=Decode(bytes,hex.Checked,utf8);
            if(value.Length==0)continue;
            if(stamp.Checked)text.Append(DateTime.Now.ToString("[HH:mm:ss.fff] "));
            text.Append(value);
        }
        if(text.Length>0){
            if(view.TextLength>750000)view.Text=view.Text.Substring(view.TextLength-300000);
            view.AppendText(text.ToString());
            if(log!=null)try{log.Write(text.ToString());log.Flush();if(log.BaseStream.Length>=67108864){EndLog();state.Text="日志已达到 64 MiB，停止保存。";}}
            catch(Exception e){EndLog();state.Text=e.Message;}
        }
        if(fault!=null && port!=null && !changing)Toggle();
    }
    async void Send(){
        if(sending||changing)return;
        try{
            var p=port;if(p==null)throw new InvalidOperationException("请先打开串口。");
            var block=Encode(input.Text,hex.Checked,tail.SelectedIndex);sending=true;
            await Task.Run(()=>p.Write(block,0,block.Length));state.Text="已发送 "+block.Length+" 字节";
        }catch(Exception e){state.Text=e.Message;}finally{sending=false;}
    }
    void EndLog(){if(log!=null)try{log.Dispose();}catch(IOException){}finally{log=null;logButton.Text="开始日志";}}
    void ToggleLog(){
        if(log!=null){EndLog();return;}
        try{
            using(var dialog=new SaveFileDialog{Filter="本地文本日志|*.log",FileName="serial-"+DateTime.Now.ToString("yyyyMMdd-HHmmss")+".log"}){
                if(dialog.ShowDialog(this)!=DialogResult.OK)return;
                var target=dialog.FileName;
                if(target.StartsWith(@"\\") || new DriveInfo(Path.GetPathRoot(target)).DriveType==DriveType.Network)throw new IOException("请保存至本地磁盘。");
                for(var d=Directory.GetParent(target);d!=null;d=d.Parent)
                    if((d.Attributes&FileAttributes.ReparsePoint)!=0)throw new IOException("请勿保存至链接目录。");
                log=new StreamWriter(new FileStream(target,FileMode.CreateNew,FileAccess.Write,FileShare.Read),new UTF8Encoding(false));
                logButton.Text="停止日志";
            }
        }catch(Exception e){state.Text=e.Message;}
    }
    protected override void Dispose(bool disposing){if(disposing){stopped=true;timer.Dispose();EndLog();var active=port;port=null;if(active!=null)Task.Run(()=>{try{active.Dispose();}catch{}});}base.Dispose(disposing);}
    [STAThread]static int Main(){
        if(!Allowed())return 3;
        Application.EnableVisualStyles();Application.SetCompatibleTextRenderingDefault(false);
        try{using(var win=new SerialDesk())Application.Run(win);return 0;}
        catch(Exception ex){MessageBox.Show(ex.Message,"Arke 串口终端");return 1;}
    }
}

public static class SerialExport {
    public static Form Open(){
        if(!SerialDesk.Allowed())throw new InvalidOperationException("串口组件已关闭。");
        return new SerialDesk{TopLevel=false,MinimumSize=Size.Empty,FormBorderStyle=FormBorderStyle.None,Dock=DockStyle.Fill};
    }
}
