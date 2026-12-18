"""Check a complete manual-default installer without installing or opening any device."""
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import tempfile
import zipfile
from build_remote import REMOTE_FILES, ROOT
from build_panel import PANEL_FILES

installer = Path(sys.argv[1]).resolve(strict=True)
actual = sha256(installer.read_bytes()).hexdigest().upper()
assert installer.with_suffix('.exe.sha256').read_text('ascii').split() == [actual, installer.name]
with tempfile.TemporaryDirectory(dir=ROOT / 'target') as tmp:
    app = Path(tmp) / 'test release'
    subprocess.run([installer, '--verify', app], check=True, timeout=120)
    (app / 'data').mkdir()
    cfg = app / 'network.ini'
    initial = cfg.read_text('utf-8-sig').splitlines()
    assert 'mode=manual' in initial and 'history=0' in initial
    assert 'tools=search,files,preview,projects,disk,sync,workspaces,commands' in initial
    assert (app / 'README.zh-CN.md').read_bytes() == (ROOT / 'distribution/README.zh-CN.md').read_bytes()
    for part in PANEL_FILES:
        assert (app / part).read_bytes() == (ROOT / 'target/ysj4/panel' / part).read_bytes()
    assert not list(app.glob('*Ssh*.dll'))
    assert subprocess.run([app/'ArkePanel.exe'],timeout=10).returncode==2
    assert subprocess.run([app/'ArkePanel.exe','0','0'],timeout=10).returncode==3
    for name, expected in [('Serial', ['ArkeSerial.exe']), ('Remote', REMOTE_FILES)]:
        dest = app / name
        assert not dest.exists()
        pkg = app / (name + '.pkg')
        assert pkg.read_bytes() == (ROOT / 'target/distribution' / pkg.name).read_bytes()
        with zipfile.ZipFile(pkg) as part:
            assert part.testzip() is None
            assert sorted(part.namelist()) == sorted(expected)
            for entry in expected:
                part.extract(entry, dest)
    def run(name, expected):
        child = subprocess.run([app / name / ('Arke' + name + '.exe')], timeout=10, cwd=app)
        assert child.returncode == expected, (name, child.returncode, expected)
    run('Serial', 3)
    run('Remote', 3)
    # No directory argument. The enabled client should reject arguments without showing a form.
    for policy, result in [
        ('mode=manual\ntools=remote\n', 2),
        ('mode=intranet\ntools=remote\n', 3),
        ('mode=offline\ntools=remote\n', 3),
        ('mode=manual\ntools=ssh\n', 3),
        ('mode=unknown\ntools=remote\n', 3),
        ('mode=manual\nmode=offline\ntools=remote\n', 3),
        ('mode=manual\ntools=remote\ntools=ssh\n', 3),
        ('', 3),
    ]:
        cfg.write_bytes(policy.encode('ascii'))
        run('Remote', result)
    cfg.unlink()
    run('Remote', 3)
    run('Serial', 3)
print('Release checksum, docs, component manifests and 14 startup checks passed.', actual)
