using System;
using System.IO;
using System.Text;
using System.Linq;
using System.Threading;
using System.Threading.Tasks;
using System.Collections.Concurrent;
using Renci.SshNet;
using Renci.SshNet.Common;

internal sealed partial class Link : IDisposable {
    internal readonly Profile Profile;
    internal SftpClient Files;
    internal SshClient Client;
    internal ShellStream Shell;
    PrivateKeyFile key;
    readonly CancellationTokenSource stop=new CancellationTokenSource();
    readonly BlockingCollection<byte[]> input=new BlockingCollection<byte[]>(1024);
    internal readonly BlockingCollection<byte[]> Output=new BlockingCollection<byte[]>(128);
    internal string Initial;
    int closing;
    internal volatile string Reason;
    internal bool Live=>closing==0 && Reason==null && Client?.IsConnected==true && Files?.IsConnected==true;
    internal Link(Profile profile){Profile=profile.Valid();}
    internal void Connect(string password,string keyPath,Func<string,bool> confirm,CancellationToken token){
        Gate.Demand();token.ThrowIfCancellationRequested();
        if(!String.IsNullOrWhiteSpace(keyPath)){
            Gate.Local(keyPath,false);
            Gate.Require(new FileInfo(keyPath).Length<=1024*1024,"密钥文件过大。");
            key=new PrivateKeyFile(keyPath,String.IsNullOrEmpty(password)?null:password);
        }
        string pinned=null;string refused=null;
        ConnectionInfo Config(){
            var auth=key!=null?(AuthenticationMethod)new PrivateKeyAuthenticationMethod(Profile.User,key):new PasswordAuthenticationMethod(Profile.User,password);
            var cfg=new ConnectionInfo(Profile.Host,Profile.Port,Profile.User,auth){Timeout=TimeSpan.FromSeconds(18),RetryAttempts=1};
            foreach(var name in cfg.HostKeyAlgorithms.Keys.Where(x=>x=="ssh-rsa"||x.Contains("dss")||x.StartsWith("ssh-rsa-cert")).ToArray())
                cfg.HostKeyAlgorithms.Remove(name);
            foreach(var name in cfg.KeyExchangeAlgorithms.Keys.Where(x=>x.Contains("sha1")||x.Contains("group1-")).ToArray())cfg.KeyExchangeAlgorithms.Remove(name);
            foreach(var name in cfg.Encryptions.Keys.Where(x=>x.Contains("-cbc")||x.Contains("3des")).ToArray())cfg.Encryptions.Remove(name);
            foreach(var name in cfg.HmacAlgorithms.Keys.Where(x=>x.Contains("sha1")||x.Contains("md5")).ToArray())cfg.HmacAlgorithms.Remove(name);
            return cfg;
        }
        void Trust(object sender,HostKeyEventArgs e){
            e.CanTrust=false;
            string print=e.HostKeyName+" SHA256:"+e.FingerPrintSHA256;
            try {
                if(token.IsCancellationRequested || !Gate.Allowed())return;
                if(pinned==null && Book.Verify(Profile,print,confirm))pinned=print;
                if(pinned!=print){refused="主机指纹未获确认或与原记录不符。连接已拒绝，请联系管理员核实。";return;}
                e.CanTrust=!token.IsCancellationRequested && Gate.Allowed();
            }catch(Exception ex){refused=ex.Message;}
        }
        try{
            Client=new SshClient(Config()){KeepAliveInterval=TimeSpan.FromSeconds(25)};
            Client.HostKeyReceived+=Trust;
            Client.Connect();
            token.ThrowIfCancellationRequested();Gate.Demand();
            Files=new SftpClient(Config()){OperationTimeout=TimeSpan.FromSeconds(25),KeepAliveInterval=TimeSpan.FromSeconds(25)};
            Files.HostKeyReceived+=Trust;
            Files.Connect();
            token.ThrowIfCancellationRequested();Gate.Demand();
            Initial=Gate.Dir(Profile.Folder==""?Files.WorkingDirectory:Profile.Folder);
            Shell=Client.CreateShellStream("xterm-256color",100,26,900,500,32768);
            Client.ErrorOccurred+=(s,e)=>Lost("SSH 连接已中断");
            Files.ErrorOccurred+=(s,e)=>Lost("SFTP 连接已中断");
            Task.Run((Action)ReadLoop);
            Task.Run((Action)WriteLoop);
        }catch(Exception ex){
            Dispose();
            if(refused!=null)throw new InvalidOperationException(refused,ex);
            throw;
        }finally{password=null;}
    }
    void Lost(string message){if(closing==0){Reason=message;stop.Cancel();}}
    void ReadLoop(){
        try{
            var buffer=new byte[16384];
            while(!stop.IsCancellationRequested){
                int count=Shell.Read(buffer,0,buffer.Length);
                if(count==0)break;
                var bytes=new byte[count];Buffer.BlockCopy(buffer,0,bytes,0,count);
                Output.Add(bytes,stop.Token);
            }
        }catch(Exception){}
        finally{Lost("终端已退出或连接中断");}
    }
    void WriteLoop(){
        try{
            foreach(var block in input.GetConsumingEnumerable(stop.Token)){
                Gate.Demand();
                Shell.Write(block,0,block.Length);Shell.Flush();
            }
        }catch(Exception){Lost("终端写入失败");}
    }
    internal void Send(string text){
        Gate.Require(Live && text.Length<=16384,"会话不可用或输入过长。");
        Gate.Require(input.TryAdd(Encoding.UTF8.GetBytes(text)),"输入队列已满，请稍候。");
    }
    internal void Resize(int columns,int rows){
        if(columns<2||columns>500||rows<1||rows>300)return;
        Task.Run(()=>{try{if(Live)Shell.ChangeWindowSize((uint)columns,(uint)rows,0,0);}catch(Exception){}});
    }
    internal const string FollowHook="if [ -n \"$BASH_VERSION\" ]; then __arke_pwd(){ printf '\\033]7;file://localhost%s\\007' \"$PWD\"; }; PROMPT_COMMAND=\"__arke_pwd; $PROMPT_COMMAND\"; fi";
    internal const string MonitorScript=@"LC_ALL=C; export LC_ALL
printf 'CPU / 1s   '; awk '/^cpu /{a=$2+$3+$4+$5+$6+$7+$8+$9; i=$5+$6;system(""sleep 1"");getline t < ""/proc/stat""; split(t,b); d=b[2]+b[3]+b[4]+b[5]+b[6]+b[7]+b[8]+b[9]-a; if(d>0)printf ""%.1f%%\n"",100*(1-(b[5]+b[6]-i)/d);exit}' /proc/stat
awk '/^MemTotal:/{t=$2}/^MemAvailable:/{a=$2}END{if(t)printf ""RAM        %.1f / %.1f MiB\n"",(t-a)/1024,t/1024}' /proc/meminfo
df -hP .
awk -F'[: ]+' '/:/{n=($1=="""")?2:1;printf ""%s   RX %.1f MiB   TX %.1f MiB\n"",$n,$(n+1)/1048576,$(n+9)/1048576}' /proc/net/dev";
    static string Collect(Stream stream){
        using(var reader=new StreamReader(stream,Encoding.UTF8,true,8192,true)){
            var text=new StringBuilder();var buffer=new char[4096];int n;
            while((n=reader.Read(buffer,0,buffer.Length))>0){
                int keep=Math.Min(n,262144-text.Length);if(keep>0)text.Append(buffer,0,keep);
                if(keep<n && text.Length==262144)text.AppendLine("\n… 已截断");
            }
            return text.ToString();
        }
    }
    internal sealed class Result {internal string Text;internal int? Status;}
    internal Result Execute(string cwd,string command,CancellationToken token,int seconds=600){
        Gate.Demand();token.ThrowIfCancellationRequested();
        Gate.Require(Live && !String.IsNullOrWhiteSpace(command) && command.Length<=4096 && !command.Contains("\0"),"命令无效或会话已断开。");
        using(var cmd=Client.CreateCommand(Gate.Cd(cwd)+" && (\n"+command+"\n)")){
            cmd.CommandTimeout=TimeSpan.FromSeconds(seconds);
            using(var linked=CancellationTokenSource.CreateLinkedTokenSource(token,stop.Token)){
                linked.CancelAfter(TimeSpan.FromSeconds(seconds));
                var pending=cmd.ExecuteAsync(linked.Token);
                var stdout=Task.Run(()=>Collect(cmd.OutputStream));
                var stderr=Task.Run(()=>Collect(cmd.ExtendedOutputStream));
                pending.GetAwaiter().GetResult();
                Gate.Require(Task.WaitAll(new Task[]{stdout,stderr},4000),"命令输出超时。");
                return new Result{Text=stdout.Result+(stderr.Result.Length==0?"":"\n"+stderr.Result),Status=cmd.ExitStatus};
            }
        }
    }
    public void Dispose(){
        if(Interlocked.Exchange(ref closing,1)!=0)return;
        stop.Cancel();
        try{Shell?.Dispose();}catch(Exception){}
        try{Files?.Dispose();}catch(Exception){}
        try{Client?.Dispose();}catch(Exception){}
        try{key?.Dispose();}catch(Exception){}
    }
}
