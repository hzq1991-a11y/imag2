"""Interrupt only our own child process. All inputs and outputs live in a new directory."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
from e2e import ROOT, jpeg_fixture, sha256, check


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--exe', type=Path, default=ROOT / 'target/release/imag2.exe')
    exe = parser.parse_args().exe.resolve()
    work = Path(tempfile.mkdtemp(prefix='resume-', dir=ROOT / 'out'))
    print(f'Checking {exe} in {work}', flush=True)
    src = work / '输入'
    dst = work / '输出'
    src.mkdir()
    dst.mkdir()
    journal = work / '进度.jsonl'
    count = 64
    for i in range(count):
        (src / f'{i:03}.jpg').write_bytes(jpeg_fixture().replace(b'imag2', f'{i:05}'.encode()))
    sentinel = dst / '000.jxl'
    sentinel.write_bytes(b'pre-existing')
    command = [exe, 'run', '--workflow', ROOT / 'examples/jpeg-to-jxl.json', '--workers', '1',
               '--collision', 'number', '--manifest', journal, '-o', dst, src]
    with (work / 'first.stderr').open('xb') as log:
        child = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=log, cwd=work)
        try:
            deadline = time.monotonic() + 30
            while not (dst / '002.jxl').exists():
                check(child.poll() is None and time.monotonic() < deadline, 'did not observe commit')
                time.sleep(.002)
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(timeout=5)
    def snapshot():
        return {p.name: (p.stat().st_mtime_ns, sha256(p)) for p in dst.glob('*.jxl') if not p.name.startswith('.imag2-')}
    before = snapshot()
    done = len(before) - 1
    check(3 <= done < count and '000_2.jxl' in before, 'did not interrupt in flight')
    print(f'Interrupted after {done} commits', flush=True)
    def run(name, code=0, path=journal):
        with (work / f'{name}.stderr').open('xb') as log, (work / f'{name}.json').open('xb') as stdout:
            proc = subprocess.run([exe, 'resume', path], cwd=work, stdout=stdout, stderr=log, timeout=60)
        check(proc.returncode == code, f'{name} unexpected exit {proc.returncode}')
        if not code:
            return json.loads((work / f'{name}.json').read_text(encoding='utf-8'))
    first = run('resume')
    after = snapshot()
    check(len(after) == count + 1 and before.items() <= after.items(), 'changed completed files or repeated output')
    check(first['summary']['skipped'] == done and first['summary']['succeeded'] == count-done, 'unexpected resume totals')
    second = run('again')
    check(second['summary']['skipped'] == count and snapshot() == after, 'second resume repeated work')
    # Simulate a torn final success record after the atomic rename.
    torn = work / 'torn.jsonl'
    torn.write_bytes(journal.read_bytes()[:-23])
    check(run('torn', path=torn)['summary']['skipped'] == count and snapshot() == after, 'lost commit')
    damaged = work / 'bad.jsonl'
    data = bytearray(journal.read_bytes())
    data[16] ^= 1
    damaged.write_bytes(data)
    run('corrupt', 2, damaged)
    victim = dst / '001.jxl'
    victim.write_bytes(b'external replacement')
    run('changed', 2)
    check(victim.read_bytes() == b'external replacement' and sentinel.read_bytes() == b'pre-existing', 'clobber')
    summary = dict(ok=True, interrupted_after=done, resumed=first['summary'], repeated=second['summary'],
                   torn_tail=True, damaged_header_rejected=True, modified_output_protected=True,
                   temporary_files_left=len(list(dst.glob('.imag2-*'))))
    (work / 'summary.json').write_text(json.dumps(summary, indent=2), encoding='utf-8')
    print(json.dumps(summary))


if __name__ == '__main__':
    main()
