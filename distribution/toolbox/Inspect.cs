using System;
using System.IO;
using System.Collections.Generic;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows.Forms;
using System.Runtime.InteropServices;
using System.ComponentModel;
using System.Security.Cryptography;
using System.Globalization;

internal sealed partial class Tools {
    static readonly uint[] CrcTable=Enumerable.Range(0,256).Select(x=>{
        uint n=(uint)x;
        for(int j=0;j<8;j++)n=(n&1)==0?n>>1:(n>>1)^0xEDB88320u;
        return n;
    }).ToArray();
    internal static string Digest(string file,string algorithm,CancellationToken token){
        using(var stream=new FileStream(Local(file),FileMode.Open,FileAccess.Read,FileShare.Read,131072,FileOptions.SequentialScan))
        using(var sha=algorithm=="CRC32"?null:HashAlgorithm.Create(algorithm)){
            Check(algorithm=="CRC32" || sha!=null,"不支持此哈希算法。");
            uint crc=0xFFFFFFFF;
            int n;var buffer=new byte[131072];
            while((n=stream.Read(buffer,0,buffer.Length))>0){
                token.ThrowIfCancellationRequested();
                if(sha!=null)sha.TransformBlock(buffer,0,n,buffer,0);
                else for(int i=0;i<n;i++)crc=CrcTable[(crc^buffer[i])&255]^(crc>>8);
            }
            if(sha==null)return (~crc).ToString("X8");
            sha.TransformFinalBlock(buffer,0,0);
            return BitConverter.ToString(sha.Hash).Replace("-","");
        }
    }
    internal static long FirstDifference(string left,string right,CancellationToken token){
        using(var a=File.OpenRead(Local(left)))
        using(var b=File.OpenRead(Local(right))){
            var x=new byte[65536];var y=new byte[x.Length];long total=0;
            while(true){
                token.ThrowIfCancellationRequested();
                int n=a.Read(x,0,x.Length),m=b.Read(y,0,y.Length);
                for(int i=0;i<Math.Min(n,m);i++)if(x[i]!=y[i])return total+i;
                if(n!=m)return total+Math.Min(n,m);
                if(n==0)return -1;
                total+=n;
            }
        }
    }
    [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)]
    struct ProcessInfo {
        public uint Pid;
        public System.Runtime.InteropServices.ComTypes.FILETIME Start;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=256)]public string Name;
        [MarshalAs(UnmanagedType.ByValTStr,SizeConst=64)]public string Service;
        public uint Type,Status,Session,Restartable;
    }
    [DllImport("rstrtmgr.dll",CharSet=CharSet.Unicode,ExactSpelling=true)]
    static extern int RmStartSession(out uint session,uint flags,StringBuilder key);
    [DllImport("rstrtmgr.dll",CharSet=CharSet.Unicode,ExactSpelling=true)]
    static extern int RmRegisterResources(uint session,uint count,string[] paths,uint apps,IntPtr processes,uint services,IntPtr names);
    [DllImport("rstrtmgr.dll",ExactSpelling=true)]
    static extern int RmGetList(uint session,out uint needed,ref uint count,[In,Out] ProcessInfo[] items,ref uint reasons);
    [DllImport("rstrtmgr.dll",ExactSpelling=true)]
    static extern int RmEndSession(uint session);
    internal static Report Locks(string[] files){
        uint session;
        var report=new Report("未发现系统可报告的占用者。结果可能不完整。");
        int error=RmStartSession(out session,0,new StringBuilder(33));
        if(error!=0)throw new Win32Exception(error);
        try{
            error=RmRegisterResources(session,(uint)files.Length,files.Select(Local).ToArray(),0,IntPtr.Zero,0,IntPtr.Zero);
            if(error!=0)throw new Win32Exception(error);
            uint reason=0,count=0,needed;
            ProcessInfo[] entries=null;
            for(int i=0;i<4;i++){
                error=RmGetList(session,out needed,ref count,entries,ref reason);
                if(error!=234)break;
                Check(needed<=4096,"进程过多，请缩小选择。");
                count=needed;entries=new ProcessInfo[count];
            }
            if(error!=0)throw new Win32Exception(error);
            if(count>0)report.Info="系统报告 "+count+" 个使用所选文件的程序。仅查看。";
            for(int i=0;i<count;i++)report.Add("PID  "+entries[i].Pid,entries[i].Name+"  "+entries[i].Service);
            return report;
        }finally{RmEndSession(session);}
    }
    void FilesPage(){
        help.Text="选择文件后打开此页。可输入预期摘要校验首个文件。比较需要选中两个文件，显示首个不同字节。";
        var mode=Choice("SHA256","SHA512","CRC32","MD5");var expected=Input(245,"");
        ActionButton("计算与校验",()=>{
            string algo=mode.Text,want=expected.Text.Trim().Replace(" ","").Replace("-","");
            var files=FilesOnly();
            Work(t=>{
                var report=new Report(algo+"  ·  "+files.Length+" 个文件");
                foreach(var file in files){
                    string digest=Digest(file,algo,t);
                    if(file==files[0] && want!="")report.Info+=Paths.Equals(want,digest)?"  ·  首项匹配":"  ·  首项不匹配";
                    report.Add(Path.GetFileName(file),digest,file);
                }
                return report;
            });
        },true);
        ActionButton("比较两项",()=>{
            var files=FilesOnly();Check(files.Length==2,"请选择两个文件。");
            Work(t=>{long first=FirstDifference(files[0],files[1],t);return new Report(first<0?"两个文件逐字节一致。":"首个不同字节  0x"+first.ToString("X")+"  /  "+first){Details=String.Join("\n",files)};});
        });
        ActionButton("查看占用",()=>{var files=FilesOnly();Work(t=>Locks(files));});
        ActionButton("复制摘要",()=>Clipboard.SetText(Pick().B));
        var initial=new Report("选中了 "+selected.Length+" 项。");
        foreach(var path in selected)initial.Add(Path.GetFileName(path),path,path);
        ShowReport(initial);
    }
    static string HexDump(byte[] data) {
        var text=new StringBuilder();
        for(int offset=0;offset<data.Length;offset+=16){
            text.Append(offset.ToString("X8")).Append("  ");
            for(int i=0;i<16;i++)text.Append(offset+i<data.Length?data[offset+i].ToString("X2")+" ":"   ");
            text.Append("  ");
            for(int j=offset;j<Math.Min(data.Length,offset+16);j++)text.Append(data[j]>=32 && data[j]<127?(char)data[j]:'.');
            text.AppendLine();
        }
        return text.ToString();
    }
    internal static ulong Number(byte[] data,int pos,int n,bool little) {
        Check(pos>=0 && n>0 && n<=8 && pos<=data.Length-n,"文件头不完整。");
        ulong output=0;
        for(int i=0;i<n;i++)output=(output<<8)|data[pos+(little?n-i-1:i)];
        return output;
    }
    internal static string Elf(byte[] b) {
        Check(b.Length>=16 && b[0]==127 && b[1]==69 && b[2]==76 && b[3]==70 && (b[4]==1||b[4]==2) && (b[5]==1||b[5]==2),"无效 ELF 标识。");
        bool wide=b[4]==2,little=b[5]==1;
        Check(b.Length>=(wide?64:52),"ELF 文件头被截断。");
        ulong arch=Number(b,18,2,little);
        string cpu=arch==40?"ARM":arch==183?"AArch64":arch==62?"x86-64":arch==3?"x86":arch==243?"RISC-V":"Machine "+arch;
        return "ELF"+(wide?"64":"32")+"  ·  "+cpu+"  ·  "+(little?"小端":"大端")+"\n入口地址  0x"+Number(b,24,wide?8:4,little).ToString("X")+
            "\n程序头数  "+Number(b,wide?56:44,2,little)+"\n节头数    "+Number(b,wide?60:48,2,little);
    }
    internal static string IntelHex(string file,CancellationToken token) {
        long size=0,start=long.MaxValue,end=0,baseAddress=0;int count=0;bool eof=false;
        Check(new FileInfo(Local(file)).Length<=16777216,"HEX 超过 16 MiB，请使用十六进制预览。");
        using(var stream=File.OpenRead(file))
        using(var reader=new StreamReader(stream,Encoding.ASCII)){
            string line;
            while((line=reader.ReadLine())!=null){
                token.ThrowIfCancellationRequested();
                if(line.Length==0)continue;
                count++;
                Check(!eof && line[0]==':' && line.Length>=11 && line.Length<=521 && line.Length%2==1,"第 "+count+" 行格式无效。");
                var bytes=new byte[line.Length/2];int sum=0;
                for(int i=0;i<bytes.Length;i++){bytes[i]=Byte.Parse(line.Substring(1+i*2,2),NumberStyles.AllowHexSpecifier,CultureInfo.InvariantCulture);sum+=bytes[i];}
                int len=bytes[0],addr=bytes[1]*256+bytes[2],kind=bytes[3];
                Check(bytes.Length==len+5 && sum%256==0,"第 "+count+" 行校验失败。");
                if(kind==0){
                    long from=baseAddress+addr;Check(from+len<=0x100000000L,"地址溢出。");
                    start=Math.Min(start,from);end=Math.Max(end,from+len);size+=len;
                }else if(kind==1 && len==0 && addr==0)eof=true;
                else if((kind==2||kind==4)&&len==2&&addr==0)baseAddress=(bytes[4]*256L+bytes[5])<<(kind==2?4:16);
                else Check((kind==3||kind==5)&&len==4&&addr==0,"无效 HEX 记录。");
            }
        }
        Check(eof,"HEX 缺少结束记录。");
        return "Intel HEX  ·  "+count+" 条记录校验通过\n数据字节数  "+size+(size>0?"\n地址范围  0x"+start.ToString("X8")+" – 0x"+(end-1).ToString("X8"):"");
    }
    internal static Report Preview(string file,int mode,CancellationToken token) {
        var data=Prefix(file,mode==1?8192:65536);var report=new Report(Path.GetFileName(file)+"  ·  "+FormatBytes(new FileInfo(file).Length));
        string ext=Path.GetExtension(file).ToLowerInvariant();
        if(mode==0 && ext==".hex")report.Details=IntelHex(file,token);
        else if(mode==0 && (ext==".elf" || ext==".axf" || (data.Length>=4 && data[0]==127 && data[1]==69 && data[2]==76 && data[3]==70)))report.Details=Elf(data);
        else if(mode==1 || mode==0 && (ext==".bin" || data.Contains((byte)0))){
            report.Details=HexDump(data.Take(8192).ToArray());report.Info+="  ·  前 8 KiB";
        }else{
            using(var reader=new StreamReader(new MemoryStream(data),Encoding.UTF8,true))report.Details=reader.ReadToEnd();
            report.Info+="  ·  文本前 64 KiB";
        }
        if(report.Details.Length==0)report.Details="（空文件）";
        return report;
    }
    void PreviewPage(){
        help.Text="只读解析 Intel HEX 校验、ELF 头、BIN 字节和文本。选择文件后按需加载。";
        var files=selected.Where(File.Exists).ToArray();
        if(files.Length==0){status.Text="请先在 Arke 中选中文件。";return;}
        var pick=Choice(files.Select(x=>Path.GetFileName(x)).ToArray());pick.Width=300;
        var mode=Choice("自动识别","十六进制","文本");
        ActionButton("读取预览",()=>{string path=files[pick.SelectedIndex];int m=mode.SelectedIndex;Work(t=>Preview(path,m,t));},true);
    }
}
