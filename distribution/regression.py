"""Per-process tests for Windows GPUI, the shared caches and terminal lifecycle."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import subprocess
from build import ROOT, VERSION, output

REPEAT = {
    'app': ['terminal_uses_existing_window_except_for_detached',
            'command_query_is_inert_and_fills_without_running',
            'render_setup_and_apply_choices_without_installing'],
    'native': ['live_pty', 'live_submitted_commands_only', 'layouts', 'change_modes_and_rollback'],
    'remote': ['terminal_reuses_authenticated_connection_and_stops_on_disconnect',
               'cancelled_upload_preserves_old_and_racing_files'],
}


def build(lib):
    args = ['cargo', 'test', '--lib', '--locked', '--no-run', '-j', '5', '-p', 'arke-' + lib]
    if lib == 'remote':
        args.extend(['--features', 'arke-core/test-support'])
    result = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, encoding='utf8', errors='replace')
    match = re.search(r'Executable unittests .*?\((.*?\.exe)\)', result.stderr)
    if result.returncode or match is None:
        raise RuntimeError(result.stderr[-4000:])
    return (ROOT / match[1]).resolve(strict=True)


def run(exe, name, cwd):
    try:
        process = subprocess.run([exe, '--exact', name], cwd=cwd, capture_output=True, timeout=90)
    except subprocess.TimeoutExpired:
        print('TIMEOUT', name, flush=True)
        return False
    if process.returncode == 0 and b'1 passed' in process.stdout:
        return True
    print('FAILED', name, (process.stdout + process.stderr).decode('utf8', 'replace')[:1200], flush=True)
    return False


def check(lib, args):
    exe = build(lib)
    cwd = ROOT / 'crates' / lib
    def listing(*params):
        result = subprocess.check_output([exe, '--list', *params], cwd=cwd).decode('utf8')
        return [line[:-6] for line in result.splitlines() if line.endswith(': test')]
    ignored = set(listing('--ignored'))
    names = [n for n in listing() if n not in ignored]
    repeated = []
    if args.repeat:
        for suffix in REPEAT.get(lib, []):
            matches = [n for n in names if n.endswith('::' + suffix)]
            if len(matches) != 1:
                raise RuntimeError('Missing or duplicate test ' + suffix)
            repeated.extend(matches)
    if not names:
        raise RuntimeError('Empty suite ' + lib)
    passed = True
    if not args.only_repeat:
        with ThreadPoolExecutor(args.jobs) as pool:
            total = sum(pool.map(lambda n: run(exe, n, cwd), names))
        passed = total == len(names)
        print(lib, total, 'of', len(names), 'ignored', len(ignored), flush=True)
    for iteration in range(args.repeat):
        for name in repeated:
            if not run(exe, name, cwd):
                passed = False
        if repeated and (iteration + 1) % 5 == 0:
            print(lib, iteration + 1, 'cycles completed', flush=True)
    return passed


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--jobs', type=int, default=3)
    p.add_argument('--repeat', type=int, default=0)
    p.add_argument('--only-repeat', action='store_true')
    p.add_argument('--everything', action='store_true', help='Require a running Everything instance')
    args = p.parse_args()
    if args.jobs < 1 or args.repeat < 0 or (args.only_repeat and args.repeat == 0):
        p.error('invalid concurrency or repeat count')
    revision = output('git', 'rev-parse', '--short=8', 'HEAD') if (ROOT / '.git').exists() else 'source'
    os.environ.update(ARKE_NETWORK_MAX='manual', ARKE_VERSION=VERSION, ARKE_COMMIT=revision,
                      ARKE_RELEASES_REPO='', CARGO_TERM_COLOR='never')
    if args.everything:
        os.environ['ARKE_TEST_EVERYTHING'] = '1'
    libs = list(REPEAT) if args.only_repeat else ['app', 'core', 'native', 'remote']
    results = [check(lib, args) for lib in libs]
    if not all(results):
        raise SystemExit(1)
    print('PASS', libs, 'repeat', args.repeat, flush=True)


if __name__ == '__main__':
    main()
