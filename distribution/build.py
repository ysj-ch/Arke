"""Build the Windows user installer and exercise its actual embedded payload."""
import argparse,hashlib,os,subprocess,tempfile,zipfile
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
os.chdir(ROOT)
MODES=['offline','intranet','manual']
p=argparse.ArgumentParser()
p.add_argument('--network-max',choices=MODES,default='manual')
p.add_argument('--network-default',choices=MODES)
p.add_argument('--reuse',action='store_true',help='Repackage the verified matching release binary')
p.add_argument('--compile-ui',action='store_true',help='Only compile the configuration UI')
args=p.parse_args()
maximum=MODES.index(args.network_max)
default=MODES.index(args.network_default or args.network_max)
if default>maximum:p.error('network default exceeds package maximum')
version='0.13.2-ysj.4'
dest=Path('target/distribution')
dest.mkdir(exist_ok=True,parents=True)
result=Path('dist/ysj')
result.mkdir(exist_ok=True,parents=True)
app=Path('target/release/arke.exe')
def digest(path):return hashlib.sha256(path.read_bytes()).hexdigest().upper()
def run(*args,**kwargs):return subprocess.run(args,check=True,**kwargs)
if args.reuse and not Path('.git').exists():
    p.error('A git checkout is required for --reuse. Rebuild a source archive without this option.')
if not args.reuse and not args.compile_ui:
    revision=run('git','rev-parse','--short=8','HEAD',capture_output=True,text=True).stdout.strip() if Path('.git').exists() else 'source'
    env=dict(os.environ,ARKE_NETWORK_MAX=args.network_max,ARKE_COMMIT=revision,ARKE_RELEASES_REPO='',ARKE_VERSION=version)
    run(Path.home()/'.cargo/bin/cargo.exe','build','--locked','--release','--bin','arke','-j','6',env=env)
if not args.compile_ui:
    status=run(app,'--network-status',capture_output=True,text=True,timeout=15).stdout
    if 'max='+args.network_max+' ' not in status:raise RuntimeError('package ceiling mismatch: '+status)
    revision=run(app,'--version',capture_output=True,text=True,timeout=15).stdout.strip()
    if version not in revision:raise RuntimeError(revision)
    print(revision,status,flush=True)
    if args.reuse and subprocess.run(['git','diff','--quiet',revision.split('(')[-1].rstrip(')'),'--','crates/app','crates/core','crates/platform','crates/remote/src']).returncode:
        raise RuntimeError('Release code is older than the checkout. Rebuild without --reuse.')
csc=Path(os.environ['WINDIR'])/'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
build=dest/'Build.cs'
build.write_text('static class Build { public const int Max=%d,Default=%d; public const string Version="%s",Sha="%s"; }'%(maximum,default,version,digest(app) if not args.compile_ui else 'test'),encoding='utf8')
from build_remote import components
optional,manifest=components(dest,csc,maximum)
from build_panel import components as panel_components
panel,extra=panel_components(maximum)
manifest+=extra
build.write_text(build.read_text('utf8')+'\n'+manifest,encoding='utf8')
helper=dest/'ArkeTools.exe'
catalog=Path('distribution/Catalog.cs')
run(csc,'/nologo','/utf8output','/target:winexe','/platform:x64','/optimize+','/codepage:65001','/r:System.Security.dll','/out:'+str(helper),catalog,build,*sorted(Path('distribution/toolbox').glob('*.cs')))
build.write_text(build.read_text('utf8')+'\nstatic class ToolsBuild { public const string Sha="'+digest(helper)+'"; }',encoding='utf8')
def compile_cs(out,*flags):
    run(csc,'/nologo','/utf8output','/target:winexe','/platform:x64','/optimize+','/codepage:65001','/r:System.IO.Compression.dll','/r:System.IO.Compression.FileSystem.dll','/r:Microsoft.CSharp.dll','/out:'+str(out),*flags,Path('distribution/Guard.cs'),Path('distribution/Settings.cs'),catalog,build)
tools=dest/'ArkeSettings.exe'
compile_cs(tools)
if args.compile_ui:
    compile_cs(dest/'SetupTest.exe','/define:SETUP')
    raise SystemExit()
payload=dest/'payload.zip'
with zipfile.ZipFile(payload,'w',zipfile.ZIP_DEFLATED,compresslevel=6) as z:
    for path in [app,tools,helper,*optional,*panel,Path('LICENSE'),Path('NOTICE'),Path('distribution/README.zh-CN.md'),Path('distribution/Firewall.ps1')]:
        z.write(path,path.name)
suffix=args.network_max if maximum==default else args.network_max+'-default-'+MODES[default]
setup=result/f'Arke-{version}-x64-{suffix}-setup.exe'
compile_cs(setup,'/define:SETUP','/resource:'+str(payload)+',payload')
with tempfile.TemporaryDirectory(dir=dest) as tmp:
    check=Path(tmp)/'verify'
    run(setup,'--verify',check.resolve(),timeout=120)
    print((check/'verified.txt').read_text())
setup.with_suffix('.exe.sha256').write_text(digest(setup)+'  '+setup.name+'\n',encoding='ascii')
print(setup,digest(setup))
