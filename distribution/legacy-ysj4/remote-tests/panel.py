"""Isolated panel integration checks with real local pseudoconsoles and a loopback-only SSH fixture."""
import asyncio,os,secrets,subprocess,shutil,sys,tempfile,zipfile
from pathlib import Path
from functools import partial
import asyncssh
root=Path(__file__).resolve().parents[2]
cache=root/'target/ysj4'
images=cache/'images'
images.mkdir(exist_ok=True,parents=True)
async def main():
    with tempfile.TemporaryDirectory(dir=cache,ignore_cleanup_errors=True) as td:
        temp=Path(td)
        stage=shutil.copytree(cache/'probe',temp/'Panel')
        (stage/'data').mkdir()
        for key in ('Remote','Serial'):
            with zipfile.ZipFile(root/'target/distribution'/(key+'.pkg')) as part:
                part.extractall(stage/key)
        files=temp/'server'
        (files/'work').mkdir(parents=True)
        (files/'work'/'status.txt').write_text("OK")
        hostkey=asyncssh.generate_private_key('ssh-ed25519')
        password=secrets.token_urlsafe()
        class LocalOnly(asyncssh.SSHServer):
            def begin_auth(self,user):return True
            def password_auth_supported(self):return True
            def validate_password(self,user,secret):return user=='fixture' and secret==password
        async def shell(p):
            p.stdout.write('Welcome to loopback\r\n')
            while not p.is_closing():
                try:
                    line=await p.stdin.readline()
                    if not line:break
                    p.stdout.write('No shell commands executed\r\n')
                except (asyncssh.TerminalSizeChanged,asyncssh.BreakReceived,asyncssh.SignalReceived):
                    continue
                except asyncssh.ConnectionLost:break
        listener=await asyncssh.listen('127.0.0.1',0,server_factory=LocalOnly,server_host_keys=[hostkey],
            process_factory=shell,sftp_factory=partial(asyncssh.SFTPServer,chroot=str(files)),encoding='utf-8',line_editor=False)
        try:
            args=[str(images),str(listener.get_port()),hostkey.get_fingerprint()]
            proc=await asyncio.create_subprocess_exec(stage/'ArkePanel.exe',*args,cwd=stage,env=dict(os.environ,ARKE_FIXTURE=password))
            try:code=await asyncio.wait_for(proc.wait(),92)
            except asyncio.TimeoutError:
                proc.kill();await proc.wait();raise
            if code: raise SystemExit(code)
        finally:
            listener.close();await listener.wait_closed()
if __name__=='__main__':asyncio.run(main())
