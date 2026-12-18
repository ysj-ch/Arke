"""Build the GPUI installer from the same Rust executable as the file manager."""
from hashlib import sha256
from pathlib import Path
import argparse
import os
import re
import shutil
import struct
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
VERSION = '0.13.2-ysj.5'
MODES = ('offline', 'intranet', 'manual')
MAGIC = b'ARKEN5!\n'


def checked(*args, **kwargs):
    return subprocess.run(args, check=True, cwd=ROOT, **kwargs)


def output(*args):
    return checked(*args, capture_output=True, encoding='utf8', timeout=30).stdout.strip()


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def validate_pe(data):
    require(data[:2] == b'MZ', 'expected a Windows executable')
    pe = struct.unpack_from('<I', data, 0x3c)[0]
    require(data[pe:pe+6] == b'PE\0\0\x64\x86', 'expected AMD64')
    header = pe + 24
    require(struct.unpack_from('<H', data, header)[0] == 0x20b, 'expected PE32+')
    require(struct.unpack_from('<II', data, header + 112 + 14 * 8) == (0, 0), 'unexpected CLR header')
    require(data[-41:-33] != MAGIC, 'installer cannot wrap an installer')


def package(data, default):
    validate_pe(data)
    head = data + MAGIC + bytes([MODES.index(default)])
    return head + sha256(head).digest()


def checksum(file):
    with file.open('rb') as inp:
        h = sha256()
        for data in iter(lambda: inp.read(1024 * 1024), b''):
            h.update(data)
    return h.hexdigest().upper()


def sidecar(file):
    file.with_name(file.name + '.sha256').write_text(
        f'{checksum(file)}  {file.name}\n', encoding='ascii', newline='\n')


def validate(installer, destination, default, expected):
    checked(installer, '--verify', destination, timeout=120)
    require((destination / 'verified.txt').read_text('utf8') == f'{VERSION} {default}', 'wrong trailer')
    root = destination / 'Arke-YSJ'
    recovery = destination / 'Arke-YSJ-Recovery'
    for binary in [root / 'arke.exe', root / 'ArkeSettings.exe', root / 'ArkeShell.exe',
                   recovery / 'arke.exe', recovery / 'Restore.exe', recovery / 'Recovery.exe']:
        require(checksum(binary) == expected, f'payload mismatch {binary}')
    require(len(list(destination.rglob('*.exe'))) == 6, 'unlisted executable')
    require(not list(destination.rglob('*.dll')), 'unlisted library')
    for name, source in [('README.zh-CN.md', 'distribution/NATIVE.zh-CN.md'),
                         ('LICENSE', 'LICENSE'), ('NOTICE', 'NOTICE')]:
        require(checksum(root / name) == checksum(ROOT / source), name)
    require((root / 'integration.once').read_bytes() == b'off', 'unexpected folder takeover')
    cfg = (root / 'network.ini').read_text('utf8').splitlines()
    require(len(cfg) == len(dict(row.split('=', 1) for row in cfg)), 'duplicate keys')
    require({f'mode={default}', 'history=0', 'api=1', 'warm=0', 'admin=0',
             'tools=search,files,preview,projects,disk,sync,workspaces,commands'} <= set(cfg), str(cfg))
    for component in ['Remote', 'Serial']:
        require(not (root / component / 'native.json').exists(), 'unexpected optional component')
    return root


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--network-max', choices=MODES, default='manual')
    p.add_argument('--network-default', choices=MODES)
    p.add_argument('--reuse', action='store_true', help='Package a matching release build from this checkout')
    args = p.parse_args()
    maximum = args.network_max
    default = args.network_default or maximum
    if MODES.index(default) > MODES.index(maximum):
        p.error('network default exceeds package maximum')
    if args.reuse and not (ROOT / '.git').exists():
        p.error('--reuse requires a checkout')
    if not args.reuse:
        revision = output('git', 'rev-parse', '--short=8', 'HEAD') if (ROOT / '.git').exists() else 'source'
        env = dict(os.environ, ARKE_NETWORK_MAX=maximum, ARKE_COMMIT=revision,
                   ARKE_RELEASES_REPO='', ARKE_VERSION=VERSION)
        cargo = shutil.which('cargo') or Path.home() / '.cargo/bin/cargo.exe'
        checked(cargo, 'build', '--locked', '--release', '--bin', 'arke', '-j', '6', env=env)
    app = ROOT / 'target/release/arke.exe'
    version = output(app, '--version')
    require(version.startswith('arke ' + VERSION + ' ('), version)
    status = output(app, '--network-status')
    require('max=' + maximum + ' ' in status, status)
    if args.reuse:
        revision = version.rsplit('(', 1)[-1].rstrip(')')
        require(re.fullmatch('[a-f0-9]{7,40}', revision), 'missing source revision')
        paths = ('Cargo.toml', 'Cargo.lock', 'crates', 'third_party',
                 'distribution/NATIVE.zh-CN.md', 'LICENSE', 'NOTICE', '.cargo')
        checked('git', 'diff', '--quiet', revision, '--', *paths)
        require(not output('git', 'ls-files', '--others', '--exclude-standard', '--', *paths),
                'untracked build inputs')
    data = app.read_bytes()
    payload = package(data, default)
    suffix = maximum if maximum == default else f'{maximum}-default-{default}'
    name = f'Arke-{VERSION}-x64-{suffix}-setup.exe'
    out = ROOT / 'dist/ysj' / name
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=ROOT / 'target') as tmp:
        staged = Path(tmp) / name
        staged.write_bytes(payload)
        validate(staged, Path(tmp) / 'verified release', default, sha256(data).hexdigest().upper())
        os.replace(staged, out)
    sidecar(out)
    print(version, status)
    print(out, checksum(out), flush=True)


if __name__ == '__main__':
    main()
