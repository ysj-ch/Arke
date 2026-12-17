"""Exercise the real tool sources and helper with an isolated portable settings directory."""
from pathlib import Path
import os, subprocess, tempfile, shutil
from concurrent.futures import ThreadPoolExecutor
csc=Path(os.environ['WINDIR'])/'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
dest=Path("target/distribution").resolve()
images=dest/'test-images'
images.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(dir="target") as folder:
    root=Path(folder).resolve()
    (root/'data').mkdir()
    tests=root/'test.exe'
    build=root/'Build.cs'
    build.write_text("static class Build { public const int Max=2; }")
    subprocess.run([csc,'/nologo','/utf8output','/platform:x64','/codepage:65001','/r:System.Security.dll',
        '/out:'+str(tests),'/main:ToolTests',build,Path("distribution/Catalog.cs"),Path("distribution/ToolTests.cs"),
        *sorted(Path('distribution/toolbox').glob('*.cs'))],check=True)
    subprocess.run([tests,Path.cwd(),images],check=True,timeout=90)
    helper=root/'ArkeTools.exe'
    shutil.copyfile(dest/'ArkeTools.exe',helper)
    def record(n):
        subprocess.run([helper,'--record',root],input='echo 并发'.encode(),check=True,timeout=10)
    with ThreadPoolExecutor(max_workers=4) as workers:
        list(workers.map(record,range(12)))
    subprocess.run([tests,"verify"],check=True,timeout=15)
    (root/"network.ini").write_text("mode=manual\ntools=commands\nhistory=0\n")
    store=root/'data/tools/records.bin'
    snapshot=store.read_bytes()
    record(0)
    assert store.read_bytes()==snapshot
    print("Disabled history: OK")
