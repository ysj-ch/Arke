"""Build the Windows dock without SSH dependencies. Only the optional Remote package carries SSH.NET."""
import hashlib, os, shutil, subprocess, sys
from pathlib import Path
from build_remote import CACHE, ROOT, SRC, terminal

PANEL_FILES = ['ArkePanel.exe','ArkePanel.exe.config','Microsoft.Web.WebView2.Core.dll',
               'Microsoft.Web.WebView2.WinForms.dll','WebView2Loader.dll','Panel-NOTICES.txt']

def compile_panel(maximum,probe=False):
    terminal()
    project=ROOT/'distribution/panel/ArkePanel.csproj'
    env=dict(os.environ,DOTNET_CLI_TELEMETRY_OPTOUT='1',DOTNET_NOLOGO='1',
             NUGET_PACKAGES=str(CACHE/'nuget'),DOTNET_CLI_HOME=str(CACHE))
    target=ROOT/'target/ysj4'/('probe' if probe else 'panel')
    target.mkdir(parents=True,exist_ok=True)
    definitions=ROOT/'target/distribution/PanelBuild.cs'
    definitions.parent.mkdir(parents=True,exist_ok=True)
    definitions.write_text('static class Build {public const int Max='+str(maximum)+';}\n','utf8')
    subprocess.run(['dotnet','restore',project,'--locked-mode','--configfile',SRC/'NuGet.Config'],check=True,env=env)
    subprocess.run(['dotnet','build',project,'-c','Release','--no-restore','-o',target,
                    '-p:Probe='+str(probe).lower()],check=True,env=env)
    # The optional SSH backend loads into this process and needs its generated binding redirects.
    if maximum==2:
        shutil.copyfile(CACHE/'release/ArkeRemote.exe.config',target/'ArkePanel.exe.config')
    notices=['Microsoft WebView2 SDK 1.0.4402.50']
    sdk=CACHE/'nuget/microsoft.web.webview2/1.0.4402.50'
    for f in sdk.iterdir():
        if f.name.lower() in ('license.txt','license.md','notice.txt','third-party-notices.txt'):
            notices.append(f.read_text('utf8',errors='replace'))
    for bundle in ['xterm','addon-fit']:
        notices.append((CACHE/(bundle+'.LICENSE.txt')).read_text('utf8'))
    (target/'Panel-NOTICES.txt').write_text('\n\n'.join(notices),encoding='utf8')
    return target

def components(maximum):
    target=compile_panel(maximum)
    files=[target/name for name in PANEL_FILES]
    hashes=[hashlib.sha256(f.read_bytes()).hexdigest().upper() for f in files]
    def array(values):return '{'+','.join('"'+s+'"' for s in values)+'}'
    cs='static class PanelFiles {public static readonly string[] Names='+array(PANEL_FILES)+';public static readonly string[] Hashes='+array(hashes)+';}\n'
    return files,cs

if __name__=='__main__':compile_panel(2,'--probe' in sys.argv)
