using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;

internal sealed partial class Tools {
    // Everything's documented local Unicode IPC v1. The wire format uses 32-bit
    // HWND fields even in a 64-bit process. No vendor DLL is loaded into Arke.
    sealed class ReplyWindow : NativeWindow,IDisposable {
        const int CopyData=0x4a;
        const int Reply=0x41524b32;
        [StructLayout(LayoutKind.Sequential)]
        struct Packet {public IntPtr Id;public int Size;public IntPtr Data;}
        [DllImport("user32.dll",CharSet=CharSet.Unicode)]
        static extern IntPtr FindWindow(string cls,string title);
        [DllImport("user32.dll",CharSet=CharSet.Unicode)]
        static extern IntPtr SendMessageTimeout(IntPtr window,uint message,IntPtr from,ref Packet data,uint flags,uint ms,out IntPtr result);
        byte[] reply;
        bool received;
        protected override void WndProc(ref Message msg) {
            if(msg.Msg!=CopyData){base.WndProc(ref msg);return;}
            msg.Result=IntPtr.Zero;
            if(received || msg.LParam==IntPtr.Zero)return;
            var packet=(Packet)Marshal.PtrToStructure(msg.LParam,typeof(Packet));
            if(packet.Id.ToInt64()!=Reply || packet.Size<28 || packet.Size>4194304 || packet.Data==IntPtr.Zero)return;
            reply=new byte[packet.Size];
            Marshal.Copy(packet.Data,reply,0,reply.Length);
            received=true;
            msg.Result=new IntPtr(1);
        }
        internal byte[] Request(string text,CancellationToken token){
            IntPtr client=FindWindow("EVERYTHING_TASKBAR_NOTIFICATION",null);
            Check(client!=IntPtr.Zero,"未发现 Everything 客户端。请先打开 Everything。");
            CreateHandle(new CreateParams{Caption="Arke local search",Parent=new IntPtr(-3)});
            byte[] query=Encoding.Unicode.GetBytes(new string('\0',10)+text+"\0");
            Buffer.BlockCopy(BitConverter.GetBytes(unchecked((uint)Handle.ToInt64())),0,query,0,4);
            Buffer.BlockCopy(BitConverter.GetBytes(Reply),0,query,4,4);
            Buffer.BlockCopy(BitConverter.GetBytes(1000),0,query,16,4);
            var pin=GCHandle.Alloc(query,GCHandleType.Pinned);
            try {
                var packet=new Packet{Id=new IntPtr(2),Size=query.Length,Data=pin.AddrOfPinnedObject()};
                IntPtr result;
                Check(SendMessageTimeout(client,CopyData,Handle,ref packet,2,1200,out result)!=IntPtr.Zero && result!=IntPtr.Zero,"Everything 未响应。");
            }finally{pin.Free();}
            var clock=Stopwatch.StartNew();
            while(!received && clock.ElapsedMilliseconds<3500){
                token.ThrowIfCancellationRequested();
                Application.DoEvents();
                if(!received)Thread.Sleep(12);
            }
            Check(received,"Everything 返回结果超时。");
            return reply;
        }
        public void Dispose(){if(Handle!=IntPtr.Zero)DestroyHandle();}
    }
    static string ReadText(byte[] data,int at,int min) {
        Check(at>=min && at<data.Length && at%2==0,"索引字符串偏移无效。");
        for(int offset=at;offset+1<data.Length && offset-at<=65534;offset+=2)
            if(data[offset]==0 && data[offset+1]==0)return Encoding.Unicode.GetString(data,at,offset-at);
        throw new InvalidDataException("索引字符串缺少结束符。");
    }
    internal static Report IndexedResults(byte[] data,string cwd,bool global){
        Check(data!=null && data.Length>=28 && data.Length<=4194304,"无效的 Everything 响应。");
        int count=BitConverter.ToInt32(data,20);
        Check(count>=0 && count<=1000 && (28+count*12)<=data.Length,"索引返回的数量无效。");
        var report=new Report("");int min=28+count*12;
        for(int i=0;i<count;i++){
            int item=28+i*12;
            string name=ReadText(data,BitConverter.ToInt32(data,item+4),min);
            string parent=ReadText(data,BitConverter.ToInt32(data,item+8),min);
            if(parent.Length<2 || parent[1]!=':' || !Char.IsLetter(parent[0]) || name.Length==0 ||
                name.IndexOfAny(Path.GetInvalidFileNameChars())>=0 || name=="." || name=="..")continue;
            if(parent.Length==2)parent+="\\";
            if(parent[2]!='\\')continue;
            try{
                string path=Path.GetFullPath(Path.Combine(parent,name));
                if(!global && !Inside(cwd,path))continue;
                report.Add(name,path,path);
            }catch(ArgumentException){}catch(IOException){}catch(NotSupportedException){}
        }
        report.Info="Everything 本机索引  ·  "+report.Rows.Count+" 项，索引匹配 "+BitConverter.ToUInt32(data,8)+" 项（最多取 1000 项）";
        return report;
    }
    internal static Report Indexed(string cwd,string term,bool global,CancellationToken token) {
        ThirdParty();
        Check(term.Length>0 && term.Length<=512 && !term.Contains("\"") && !term.Any(Char.IsControl),"请输入不含双引号的关键词。");
        string text=global?term:"\""+cwd.TrimEnd('\\')+"\\\" <"+term+">";
        using(var window=new ReplyWindow())return IndexedResults(window.Request(text,token),cwd,global);
    }
}
