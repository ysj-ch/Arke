"""Temporary loopback-only SSH test fixture. No server-side shell or host directory is exposed."""
from pathlib import Path
import asyncio,asyncssh,shutil,tempfile,sys,os,secrets,subprocess
from functools import partial
here=Path(__file__).resolve().parents[2]
cache=here/'target/ysj3'
images=cache/'images'
images.mkdir(exist_ok=True)
async def run():
    with tempfile.TemporaryDirectory(dir=cache,ignore_cleanup_errors=True) as tmp:
        root=Path(tmp).resolve()
        remote=root/'server'
        (remote/'work').mkdir(parents=True)
        (root/'data').mkdir()
        (root/'local').mkdir()
        (remote/'work'/'example.txt').write_bytes('Hello 世界\n'.encode())
        (remote/'work'/'test.bin').write_bytes(bytes(range(256))*1024)
        app=shutil.copytree(cache/'probe',root/'Remote')
        hostkey=asyncssh.generate_private_key('ssh-ed25519')
        testkey=asyncssh.generate_private_key('ssh-ed25519')
        testkey.write_private_key(root/'temporary.key')
        password=secrets.token_urlsafe()
        totals={'opened':0,'password':0,'key':0,'shell':0,'commands':0}
        class Fixture(asyncssh.SSHServer):
            def connection_made(self,conn):totals['opened']+=1
            def begin_auth(self,username):return True
            def password_auth_supported(self):return True
            def public_key_auth_supported(self):return True
            def validate_password(self,user,pw):
                totals['password']+=1
                return user=='fixture' and pw==password
            def validate_public_key(self,user,key):
                totals['key']+=1
                return user=='fixture' and key==testkey.convert_to_public()
        async def process(p):
            if p.command is not None:
                totals['commands']+=1
                if '/proc/stat' in p.command:
                    p.stdout.write('CPU / 1s  10%\nRAM  12 MiB\ndisk test\nRX 1 TX 2\n')
                elif 'long-test' in p.command:
                    await asyncio.sleep(4)
                elif 'large-test' in p.command:
                    p.stdout.write('z'*600000)
                elif 'fail-test' in p.command:
                    p.stderr.write('compile failed\n');p.exit(17);return
                else:p.stdout.write('fixture '+p.command+'\n')
                p.exit(0);return
            totals['shell']+=1
            p.stdout.write('Arke loopback ready\r\n')
            try:
                async for line in p.stdin:
                    if 'drop' in line:
                        p.channel.get_connection().abort();return
                    if 'bye' in line:
                        p.exit(0);return
                    if 'signal' in line:p.stdout.write('\033]7;file://localhost/work\007')
                    p.stdout.write('reply: '+line+'\r\n')
            except (asyncssh.BreakReceived,asyncssh.TerminalSizeChanged,asyncssh.SignalReceived,asyncssh.ConnectionLost):
                if not p.is_closing():await process(p)
        server=await asyncssh.listen('127.0.0.1',0,server_factory=Fixture,server_host_keys=[hostkey],
            process_factory=process,sftp_factory=partial(asyncssh.SFTPServer,chroot=str(remote)),encoding='utf-8',line_editor=False)
        try:
            env=dict(os.environ,ARKE_FIXTURE=password)
            p=await asyncio.create_subprocess_exec(app/'ArkeRemote.exe',str(server.get_port()),hostkey.get_fingerprint(),str(images),cwd=app,env=env)
            try:code=await asyncio.wait_for(p.wait(),150)
            except asyncio.TimeoutError:
                p.kill();await p.wait();raise
            print("Loopback counts:",totals,flush=True)
            if code:raise SystemExit(code)
            assert totals['key']>=2 and totals['password']==6 and totals['commands']==7
            assert not list(remote.rglob('*.part'))
            assert (remote/'work'/'example.txt').read_bytes()==b'updated\n'
            print("Isolated SFTP contents, no partial files and ephemeral auth: OK")
            bash=Path(os.environ['ProgramFiles'])/'Git/bin/bash.exe'
            if bash.exists():
                proc=root/'proc'
                proc.mkdir()
                (proc/'net').mkdir()
                (proc/'meminfo').write_text("MemTotal: 65536 kB\nMemAvailable: 16384 kB\n")
                (proc/'stat').write_text("cpu  100 0 20 180 0 0 0 0\n")
                (proc/'net/dev').write_text(" eth0: 1048576 0 0 0 0 0 0 0 2097152 0 0 0 0 0 0 0\n")
                script=(root/'monitor.sh').read_text('utf8').replace('/proc/','./proc/')
                (root/'monitor-fixture.sh').write_text(script,encoding='utf8',newline='\n')
                def sh(line):
                    return subprocess.run([bash,'--noprofile','--norc','-c',line],cwd=root,check=True,
                        env=dict(os.environ,PATH=str(bash.parents[1]/'usr/bin')+os.pathsep+os.environ['PATH'],BASH_ENV=''),
                        capture_output=True,timeout=12).stdout.decode('utf8','replace')
                sh("bash -n hook.sh && bash -n monitor-fixture.sh")
                out=sh("(sleep 0.3; echo 'cpu  120 0 30 250 0 0 0 0' > proc/stat) & . ./monitor-fixture.sh")
                assert '30.0%' in out and '48.0 / 64.0' in out and 'RX 1.0 MiB' in out and 'TX 2.0 MiB' in out,out
                print('Bash parsing, CPU sample, RAM and network counters: OK')
        finally:
            server.close();await server.wait_closed()
if __name__=='__main__':asyncio.run(run())
