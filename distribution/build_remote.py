"""Fetch the exact MIT-licensed xterm browser bundles, without npm scripts or runtime downloads."""
import hashlib,base64,urllib.request,tarfile,io,os,subprocess,json,zipfile
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
CACHE=ROOT/'target/ysj3'
SRC=ROOT/'distribution/remote'
CACHE.mkdir(exist_ok=True,parents=True)
def terminal():
    html=(SRC/'terminal.html').read_text('utf8')
    for pkg,version,digest in [
        ('xterm','6.0.0','TQwDdQGtwwDt+2cgKDLn0IRaSxYu1tSUjgKarSDkUM0ZNiSRXFpjxEsvc/Zgc5kq5omJ+V0a8/kIM2WD3sMOYg=='),
        ('addon-fit','0.11.0','jYcgT6xtVYhnhgxh3QgYDnnNMYTcf8ElbxxFzX0IZo+vabQqSPAjC3c1wJrKB5E19VwQei89QCiZZP86DCPF7g==')]:
        name=f'{pkg}-{version}.tgz'
        archive=CACHE/name
        if archive.exists():data=archive.read_bytes()
        else:
            with urllib.request.urlopen('https://registry.npmjs.org/@xterm/'+pkg+'/-/'+name,timeout=45) as resp:data=resp.read(10000000)
        if hashlib.sha512(data).digest()!=base64.b64decode(digest):raise RuntimeError(name+' checksum mismatch')
        if not archive.exists():archive.write_bytes(data)
        with tarfile.open(fileobj=io.BytesIO(data),mode="r:gz") as tf:
            def read(f):return tf.extractfile('package/'+f).read().decode('utf8')
            script=read('lib/'+pkg+'.js').split('//# sourceMappingURL=')[0]
            if '</script' in script.lower():raise ValueError('Unexpected JS')
            html=html.replace('/*'+pkg+'*/',script)
            if pkg=='xterm':html=html.replace('/*css*/',read('css/xterm.css'))
            (CACHE/(pkg+'.LICENSE.txt')).write_text(read('LICENSE'),'utf8')
    (CACHE/'terminal.html').write_text(html,'utf8')
def build(cap='manual',probe=False):
    terminal()
    env=dict(os.environ, DOTNET_CLI_TELEMETRY_OPTOUT='1',DOTNET_NOLOGO='1',NUGET_PACKAGES=str(CACHE/'nuget'),DOTNET_CLI_HOME=str(CACHE))
    project=SRC/'ArkeRemote.csproj'
    target=CACHE/('probe' if probe else 'release')
    subprocess.run(['dotnet','restore',project,'--configfile',SRC/'NuGet.Config','--locked-mode'],env=env,check=True)
    subprocess.run(['dotnet','build',project,'-c','Release','--no-restore','-o',target,
        '-p:RemoteCap='+cap,'-p:Probe='+str(probe).lower()],check=True,env=env)
    return target
if __name__=='__main__':
    import sys
    if '--assets' in sys.argv:terminal()
    else:build(probe='--probe' in sys.argv)

# Also used for removal on upgrades to editions which omit the remote payload.
REMOTE_FILES = (
    'ArkeRemote.exe',
    'ArkeRemote.exe.config',
    'BouncyCastle.Cryptography.dll',
    'Microsoft.Bcl.AsyncInterfaces.dll',
    'Microsoft.Bcl.Cryptography.dll',
    'Microsoft.Extensions.DependencyInjection.Abstractions.dll',
    'Microsoft.Extensions.Logging.Abstractions.dll',
    'Microsoft.Web.WebView2.Core.dll',
    'Microsoft.Web.WebView2.WinForms.dll',
    'Renci.SshNet.dll',
    'System.Buffers.dll',
    'System.Formats.Asn1.dll',
    'System.Memory.dll',
    'System.Numerics.Vectors.dll',
    'System.Runtime.CompilerServices.Unsafe.dll',
    'System.Threading.Tasks.Extensions.dll',
    'WebView2Loader.dll',
    'Remote-NOTICES.txt',
)
def components(dest,csc,maximum):
    """Payloads stay sealed until selected at install time or in settings."""
    import hashlib
    result=[]
    cs='static class Parts {\n'
    for key in ('Serial','Remote'):
        if key=='Remote' and maximum<2:
            cs+='public const string RemoteHash="";public static readonly string[] RemoteFiles={'+','.join('"'+f+'"' for f in REMOTE_FILES)+'};\n'
            continue
        if key=='Serial':
            exe=CACHE/'ArkeSerial.exe'
            subprocess.run([csc,'/nologo','/utf8output','/target:winexe','/platform:x64','/optimize+','/codepage:65001',
                            '/out:'+str(exe),ROOT/'distribution/serial/Serial.cs'],check=True)
            members=[exe]
        else:
            release=build()
            members=[release/name for name in REMOTE_FILES if name != 'Remote-NOTICES.txt']
            if not all(f.is_file() for f in members):
                raise FileNotFoundError('Incomplete remote runtime')
            notices=[]
            packages=json.loads((SRC/'packages.lock.json').read_text('utf8'))['dependencies']['.NETFramework,Version=v4.8']
            for pkg,meta in packages.items():
                if 'ReferenceAssemblies' in pkg:continue
                folder=CACHE/'nuget'/pkg.lower()/meta['resolved']
                notices.append(pkg+' '+meta['resolved']+'  https://www.nuget.org/packages/'+pkg+'/'+meta['resolved'])
                if pkg=='SSH.NET':
                    notices.append('Copyright (c) Renci 2010-2026. MIT License.\n'+(SRC/'MIT.txt').read_text('utf8'))
                for f in folder.iterdir():
                    if f.name.lower() in ('license.txt','license.md','notice.txt','third-party-notices.txt'):
                        notices.append(f.read_text('utf8',errors='replace'))
                if not any(x.name.lower().startswith('license') for x in folder.iterdir()) and pkg!='SSH.NET':
                    notices.append('Copyright (c) Microsoft Corporation. MIT License.\n'+(SRC/'MIT.txt').read_text('utf8'))
            for pkg in ['xterm','addon-fit']:notices.append((CACHE/(pkg+'.LICENSE.txt')).read_text('utf8'))
            notice=CACHE/'Remote-NOTICES.txt'
            notice.write_text('\n\n'.join(notices),encoding='utf8')
            members.append(notice)
        archive=dest/(key+'.pkg')
        with zipfile.ZipFile(archive,'w',zipfile.ZIP_DEFLATED,compresslevel=6) as z:
            for member in members:z.write(member,member.name)
        result.append(archive)
        digest=hashlib.sha256(archive.read_bytes()).hexdigest().upper()
        cs+='public const string '+key+'Hash="'+digest+'";\n'
        cs+='public static readonly string[] '+key+'Files={'+','.join('"'+f.name+'"' for f in members)+'};\n'
    return result,cs+'}\n'
