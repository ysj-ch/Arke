"""Exercise the unmodified panel from the release build in a disposable portable profile."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
from build_panel import PANEL_FILES, ROOT

csc = Path(os.environ["WINDIR"]) / "Microsoft.NET/Framework64/v4.0.30319/csc.exe"
cache = ROOT / "target/ysj4"
with tempfile.TemporaryDirectory(dir=cache) as td:
    app = Path(td) / "测试 app"
    (app / "data").mkdir(parents=True)
    for name in PANEL_FILES:
        shutil.copy2(cache / "panel" / name, app / name)
    driver = app / "arke.exe"
    subprocess.run([csc, "/nologo", "/target:exe", "/platform:x64", "/codepage:65001",
                    "/r:System.Web.Extensions.dll", "/out:" + str(driver),
                    ROOT / "distribution/remote-tests/PanelDriver.cs"], check=True)
    assert subprocess.run([app / "ArkePanel.exe", "0", "0"], cwd=app, timeout=10).returncode == 3
    subprocess.run([driver], cwd=app, check=True, timeout=68)
