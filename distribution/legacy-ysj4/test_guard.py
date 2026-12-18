"""Use only a temporary installation root and substitute Explorer and registration writes."""
from pathlib import Path
import tempfile,subprocess,time,os
def compile_cs(out,*flags):
    subprocess.run([csc,'/nologo','/target:winexe','/platform:x64','/codepage:65001','/r:System.IO.Compression.dll','/r:System.IO.Compression.FileSystem.dll','/r:Microsoft.CSharp.dll','/out:'+str(out),*flags,Path('distribution/Guard.cs'),Path('distribution/Catalog.cs'),Path('distribution/Settings.cs'),Path('target/distribution/Build.cs')],check=True)
csc=Path(os.environ["WINDIR"])/"Microsoft.NET/Framework64/v4.0.30319/csc.exe"
with tempfile.TemporaryDirectory(dir='target') as tmp:
    base=Path(tmp).resolve()
    rescue=base/'Arke-YSJ-Recovery'
    app=base/'Arke-YSJ'
    app.mkdir()
    rescue.mkdir()
    guard=base/'arke.exe'
    compile_cs(guard,'/define:TEST_GUARD')
    def failure():
        p=subprocess.run([guard,r'C:\Example Directory'],capture_output=True,timeout=13)
        assert p.returncode==1,p
    failure()
    restore=base/'restore.test'
    fallback=base/'fallback.test'
    assert restore.read_text()=='1' and fallback.read_text()=='1'
    print("Missing executable: immediate recovery")
    (rescue/'failures.txt').unlink()
    fake=base/'fake.cs'
    fake.write_text('class Crash { static int Main(){return 23;} }')
    exe=app/'arke.exe'
    subprocess.run([csc,'/nologo','/target:winexe','/out:'+str(exe),fake],check=True)
    failure();failure()
    assert restore.read_text()=='1'
    failure()
    assert restore.read_text()=='11' and fallback.read_text()=='1111'
    print("Repeated failures: restore only at threshold")
    fake.write_text('class Hang { static void Main(){System.Threading.Thread.Sleep(6500);} }')
    subprocess.run([csc,'/nologo','/target:winexe','/out:'+str(exe),fake],check=True)
    start=time.monotonic()
    failure()
    assert time.monotonic()-start>=4.9 and fallback.read_text()=='11111'
    time.sleep(2)
    print("Unresponsive child: timed fallback")
