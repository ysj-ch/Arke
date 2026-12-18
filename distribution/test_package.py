"""Check real package defaults, extracted executables and policy using local files only."""
from hashlib import sha256
from pathlib import Path
import subprocess
import sys
import tempfile

from build import ROOT, VERSION, MAGIC, MODES, checksum, output, package, require, validate


def check_policy(root, default, maximum):
    ini = root / 'network.ini'
    original = ini.read_bytes()
    app = root / 'arke.exe'
    (root / 'data').mkdir(exist_ok=True)
    try:
        require('arke ' + VERSION + ' (' in output(app, '--version'), 'version')
        cases = [
            ('offline', '192.168.1.8', False),
            ('intranet', '192.168.1.8', True),
            ('intranet', '192.168.1.8.example', False),
            ('intranet', '203.0.113.5', False),
            ('intranet', 'nas.example', False),
            ('intranet', 'fd00::12', True),
            ('manual', '203.0.113.5', True),
            ('manual', 'nas.example', True),
            ('manual\nmode=manual', 'nas.example', False),
            ('offline\nmode=manual', '192.168.1.8', False),
            ('invalid', '192.168.1.8', False),
        ]
        for mode, target, permit in cases:
            ini.write_bytes(original.replace(f'mode={default}'.encode(), f'mode={mode}'.encode()))
            status = output(app, '--network-status', target)
            expected = mode if mode in MODES else 'offline'
            if MODES.index(expected) > MODES.index(maximum):
                expected = maximum
                permit = False
            require(f'mode={expected.capitalize()} ' in status, str((mode, status)))
            require(f'allowed=Some({str(permit).lower()})' in status, str((target, status)))
        ini.unlink()
        status = output(app, '--network-status', '192.168.1.8')
        require('mode=Offline ' in status and 'allowed=Some(false)' in status, status)
        print(default, 'network decision checks passed', len(cases) + 1, flush=True)
    finally:
        ini.write_bytes(original)


def main(installer):
    expected = installer.with_suffix('.exe.sha256').read_text('ascii').split()
    require(expected == [checksum(installer), installer.name], 'sidecar mismatch')
    data = installer.read_bytes()
    require(data[-41:-33] == MAGIC and data[-32:] == sha256(data[:-32]).digest(), 'trailer')
    default = MODES[data[-33]]
    binary = data[:-41]
    require(package(binary, default) == data, 'payload round trip')
    digest = sha256(binary).hexdigest().upper()
    with tempfile.TemporaryDirectory(dir=ROOT / 'target') as tmp:
        tmp = Path(tmp)
        root = validate(installer, tmp / '初次 安装', default, digest)
        status = output(root / 'arke.exe', '--network-status')
        maximum = status.split('max=')[1].split()[0]
        require(MODES.index(default) <= MODES.index(maximum), status)
        check_policy(root, default, maximum)
        for mode in MODES[:MODES.index(maximum) + 1]:
            if mode == default:
                continue
            staged = tmp / (mode + ' 安装.exe')
            staged.write_bytes(package(binary, mode))
            path = validate(staged, tmp / mode, mode, digest)
            check_policy(path, mode, maximum)
        broken = tmp / 'bad checksum.exe'
        broken.write_bytes(data[:-1] + bytes([data[-1] ^ 1]))
        target = tmp / 'rejected'
        r = subprocess.run([broken, '--verify', target], timeout=30)
        require(r.returncode == 1 and not target.exists(), 'incorrect handling of damaged image')
        sentinel = tmp / 'keep.txt'
        sentinel.write_bytes(b'keep')
        r = subprocess.run([installer, '--verify', tmp], timeout=30)
        require(r.returncode == 1 and sentinel.read_bytes() == b'keep', 'overwrote destination')
        print('Integrity, existing destination, binary identity, components and embedded documentation OK')


if __name__ == '__main__':
    main(Path(sys.argv[1]).resolve(strict=True))
