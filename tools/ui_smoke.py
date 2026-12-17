"""Browserless UI smoke scan.

Checks: element ids referenced from JS exist in index.html (or are created in JS),
duplicate ids in index.html, and a crude bracket-balance syntax check (no node here).
"""
import pathlib
import re

root = pathlib.Path(__file__).resolve().parent.parent
ui = root / "ui"
html = (ui / "index.html").read_text(encoding="utf-8")
js = {p.name: p.read_text(encoding="utf-8") for p in ui.glob("*.js")}
all_js = "\n".join(js.values())

html_ids = re.findall(r'\bid="([^"]+)"', html)
ids = set(html_ids)
dyn = set(re.findall(r'\bid=\\?"([A-Za-z0-9_\-]+)\\?"', all_js))
dyn |= set(re.findall(r"\.id\s*=\s*[\"']([^\"']+)[\"']", all_js))

refs = {}
pat = re.compile(r"""(?:\$|getElementById)\(\s*["']([A-Za-z0-9_\-]+)["']\s*\)""")
for n, t in js.items():
    for m in pat.finditer(t):
        refs.setdefault(m.group(1), n)
missing = sorted((k, refs[k]) for k in refs if k not in ids and k not in dyn)
print("MISSING IDS:", missing)
print("DUP IDS:", sorted({i for i in html_ids if html_ids.count(i) > 1}))

pairs = {")": "(", "]": "[", "}": "{"}
for n, t in js.items():
    st = []
    i = 0
    L = len(t)
    line = 1
    err = None
    while i < L:
        c = t[i]
        if c == "\n":
            line += 1
        if t.startswith("//", i):
            j = t.find("\n", i)
            i = L if j < 0 else j
            continue
        if t.startswith("/*", i):
            j = t.find("*/", i)
            line += t[i:j].count("\n")
            i = j + 2
            continue
        if c == "/":
            k = i - 1
            while k >= 0 and t[k] in " \t":
                k -= 1
            if k < 0 or t[k] in "(,=:[!&|?{};\n" or t[: k + 1].endswith("return"):
                j = i + 1
                incls = False
                while j < L and t[j] != "\n":
                    if t[j] == "\\":
                        j += 2
                        continue
                    if t[j] == "[":
                        incls = True
                    elif t[j] == "]":
                        incls = False
                    elif t[j] == "/" and not incls:
                        break
                    j += 1
                i = j + 1
                continue
        if c in "\"'":
            j = i + 1
            while j < L and t[j] != c and t[j] != "\n":
                j += 2 if t[j] == "\\" else 1
            i = j + 1
            continue
        if c == "`":
            j = i + 1
            d = 0
            while j < L:
                if t[j] == "\\":
                    j += 2
                    continue
                if t.startswith("${", j):
                    d += 1
                    j += 2
                    continue
                if t[j] == "}" and d:
                    d -= 1
                if t[j] == "`" and not d:
                    break
                if t[j] == "\n":
                    line += 1
                j += 1
            i = j + 1
            continue
        if c in "([{":
            st.append((c, line))
        elif c in ")]}":
            if not st or st[-1][0] != pairs[c]:
                err = f"unbalanced {c} at line {line}"
                break
            st.pop()
        i += 1
    if not err and st:
        err = f"unclosed {st[-1]}"
    print("BALANCE", n, err or "ok")
