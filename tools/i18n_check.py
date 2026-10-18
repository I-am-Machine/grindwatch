"""Quick check of tr!/trf! texts against assets/i18n/*.txt (mirrors the Rust test
i18n::tests::every_text_has_its_translations, without compiling).

usage: python check_i18n.py <repo> [file.rs ...]   (no files: all of src/)
       add --unused <part> to list blocks of assets/i18n/<part>.txt no code uses
"""
import os, re, sys, glob

def unescape_block(s):
    out = []; i = 0
    while i < len(s):
        c = s[i]
        if c == '\\' and i + 1 < len(s):
            n = s[i + 1]
            if n == 'n': out.append('\n'); i += 2; continue
            if n == 't': out.append('\t'); i += 2; continue
            if n == '\\': out.append('\\'); i += 2; continue
        out.append(c); i += 1
    return ''.join(out)

def parse(path):
    entries = []; errors = []; cur = None
    for n, raw in enumerate(open(path, encoding='utf-8').read().split('\n'), 1):
        line = raw.rstrip('\r')
        if not line.strip():
            if cur: entries.append(cur); cur = None
            continue
        if line.startswith('#'): continue
        if ': ' in line: code, val = line.split(': ', 1)
        elif line.endswith(':'): code, val = line[:-1], ''
        else: errors.append(f'{path}:{n}: no "xx: " at start'); continue
        val = unescape_block(val)
        if code == 'de':
            if cur: errors.append(f'{path}:{n}: new de: without empty line before'); entries.append(cur)
            cur = {'line': n, 'de': val, 'ctx': ''}
        elif code == 'ctx':
            if not cur: errors.append(f'{path}:{n}: ctx: without de:'); continue
            cur['ctx'] = val
        elif code in ('en', 'fr', 'es'):
            if not cur: errors.append(f'{path}:{n}: {code}: without de:'); continue
            if code in cur: errors.append(f'{path}:{n}: {code}: twice')
            cur[code] = val
        else: errors.append(f'{path}:{n}: unknown language {code!r}')
    if cur: entries.append(cur)
    return entries, errors

def literal(s):
    r = literal_rest(s)
    return r[0] if r else None

def literal_rest(s):
    s = s.lstrip()
    m = re.match(r'r(#*)"', s)
    if m:
        close = '"' + m.group(1)
        body = s[m.end():]
        j = body.find(close)
        return (body[:j], body[j + len(close):]) if j >= 0 else None
    if not s.startswith('"'): return None
    out = []; i = 1
    while i < len(s):
        c = s[i]
        if c == '"': return (''.join(out), s[i + 1:])
        if c == '\\':
            n = s[i + 1]
            if n == 'n': out.append('\n'); i += 2
            elif n == 't': out.append('\t'); i += 2
            elif n == 'r': out.append('\r'); i += 2
            elif n == '0': out.append('\0'); i += 2
            elif n in '\\"\'': out.append(n); i += 2
            elif n == 'u':
                j = s.index('}', i); out.append(chr(int(s[i + 3:j], 16))); i = j + 1
            elif n == 'x': out.append(chr(int(s[i + 2:i + 4], 16))); i += 4
            elif n in '\r\n':
                i += 1
                while i < len(s) and s[i] in ' \t\r\n': i += 1
            else: return None
            continue
        out.append(c); i += 1
    return None

def holes(t):
    st = set(); nxt = 0; i = 0
    while True:
        m = re.search(r'[{}]', t[i:])
        if not m: return st
        j = i + m.start(); tail = t[j:]
        if tail.startswith('{{') or tail.startswith('}}'): i = j + 2; continue
        if tail.startswith('}'): return None
        e = tail.find('}')
        if e < 0: return None
        inner = tail[1:e]
        mm = re.fullmatch(r'(\d*)(?::\.(\d+))?', inner)
        if not mm: return None
        if mm.group(1): st.add(int(mm.group(1)))
        else: st.add(nxt); nxt += 1
        i = j + e + 1

def uses(path, root):
    src = open(path, encoding='utf-8').read()
    name = os.path.relpath(path, root).replace('\\', '/')
    out = []; bad = []
    for pat, fmt in (('tr!(', False), ('trf!(', True)):
        start = 0
        while True:
            i = src.find(pat, start)
            if i < 0: break
            start = i + len(pat)
            if i > 0 and (src[i - 1].isalnum() or src[i - 1] == '_'): continue
            ls = src.rfind('\n', 0, i) + 1
            if '//' in src[ls:i]: continue
            line = src.count('\n', 0, i) + 1
            r = literal_rest(src[start:])
            if r is None: bad.append(f'{name}:{line}: {pat} without a string literal'); continue
            t, rest = r
            ctx = ''
            rest = rest.lstrip()
            if not fmt and rest.startswith(','):
                ctx = literal(rest[1:]) or ''
            out.append((name, line, t, fmt, ctx))
    return out, bad

def main():
    args = sys.argv[1:]
    root = args.pop(0)
    unused_part = None
    if '--unused' in args:
        k = args.index('--unused'); unused_part = args[k + 1]; del args[k:k + 2]
    blocks = {}; problems = []
    for f in sorted(glob.glob(os.path.join(root, 'assets', 'i18n', '*.txt'))):
        part = os.path.basename(f)[:-4]
        es, errs = parse(f); problems += errs
        for e in es:
            key = (e.get('ctx', ''), e['de'])
            if key in blocks:
                o = blocks[key]
                if any(o.get(c) != e.get(c) for c in ('en', 'fr', 'es')):
                    problems.append(f'{part}.txt:{e["line"]}: same German text translated differently in {o["part"]}.txt:{o["line"]}: {key!r}')
                continue
            e['part'] = part; blocks[key] = e
    files = args or [f for f in glob.glob(os.path.join(root, 'src', '**', '*.rs'), recursive=True) if not f.endswith('i18n.rs')]
    used = set()
    for f in files:
        us, bad = uses(f, root); problems += bad
        for name, line, t, fmt, ctx in us:
            used.add((ctx, t))
            if fmt and holes(t) is None:
                problems.append(f'{name}:{line}: trf! supports only {{}}, {{0}}, {{:.1}}, {{0:.1}}: {t!r}')
            b = blocks.get((ctx, t))
            if not b:
                problems.append(f'{name}:{line}: no translation for {t!r}' + (f' (ctx: {ctx})' if ctx else '')); continue
            for c in ('en', 'fr', 'es'):
                v = b.get(c)
                if v is None: problems.append(f'{b["part"]}.txt:{b["line"]}: {c}: missing ({name}:{line})')
                elif not v.strip() and t.strip(): problems.append(f'{b["part"]}.txt:{b["line"]}: {c}: empty')
                elif fmt and holes(v) != holes(t): problems.append(f'{b["part"]}.txt:{b["line"]}: {c}: placeholders differ from German ({name}:{line})')
    if unused_part:
        allused = set()
        for f in glob.glob(os.path.join(root, 'src', '**', '*.rs'), recursive=True):
            if f.endswith('i18n.rs'): continue
            for _, _, t, _, ctx in uses(f, root)[0]: allused.add((ctx, t))
        for k, b in blocks.items():
            if b['part'] == unused_part and k not in allused:
                problems.append(f'{unused_part}.txt:{b["line"]}: block not used by any tr!/trf!: {k!r}')
    for p in problems: print(p)
    print(f'{len(problems)} problems, {len(used)} texts checked')
    sys.exit(1 if problems else 0)

main()
