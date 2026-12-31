"""Looks for private things in every file under the folders given, as plain text and as Windows' two-byte text."""
import re, sys
from pathlib import Path
words = ['gmail', 'nithish', 'ramamourthy', 'hawk0x', 'co-authored', 'noreply@anthropic', 'generated with', r'users[\\/]', r'/home/', r'private key', 'keystore', 'ghp_', 'gho_']
files = [f for a in sys.argv[1:] for f in Path(a).rglob('*') if f.is_file()]
print(len(files), 'files')
for w in words:
    seen = {}
    for f in files:
        b = f.read_bytes()
        for text in (b.decode('latin-1'), b[: len(b) // 2 * 2].decode('utf-16-le', 'replace'), b[1:][: (len(b) - 1) // 2 * 2].decode('utf-16-le', 'replace')):
            for m in re.finditer(w, text, re.I):
                part = re.sub(r'[^\x20-\x7e]', '.', text[max(0, m.start() - 30): m.end() + 40])
                seen.setdefault(f.name, []).append(part)
    print('WORD', w, {k: len(v) for k, v in seen.items()})
    for k, v in seen.items():
        for part in sorted(set(v))[:6]: print('    ', k, '|', part)
