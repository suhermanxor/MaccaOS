"""Uji logika peramban + web server: clean_path (keamanan jalur berkas), layout() peramban, dan render mode rich."""
import random, re, sys
from webport import render, parse_url, join_url

from webport import clean_path, fs_path

ok_cases={"/":"/","/a/b.txt":"/a/b.txt","/a/b.txt?x=1#f":"/a/b.txt","/caf%C3%A9":"/caf\u00e9","/a%2Fb":"/a/b","/%41":"/A","/dir/":"/dir/","/a.b/c..d":"/a.b/c..d"}
for t,exp in ok_cases.items(): assert clean_path(t)==exp,(t,clean_path(t))
bad=["noslash","","/../x","/a/../b","/%2e%2e/x","/%2E%2E%2Fetc","/a%00b","/a\\b","/a%5Cb","/%zz","/%4","/%","/%FF","/%c0%ae%c0%ae/x","/%+1","/%-1","/.%2e/x","/a/%2e%2e","/%2e%2e","/a/..%2f..%2fx"]
for t in bad: assert clean_path(t) is None,("seharusnya ditolak",t,clean_path(t))
# "//etc" dan "/." tidak berbahaya karena fs.kind() memakai kunci persis (404), tapi pastikan tetap di bawah /www
for t in ("//etc","/.","/./x","/a//b"):
    p=clean_path(t); assert p is not None and fs_path(p).startswith("/www"),t

# properti acak: hasil lolos TIDAK PERNAH berisi segmen "..", backslash, NUL; dan jalur fs selalu di bawah /www tanpa ".."
rng=random.Random(7); alphabet=list("/.%abcAB012zZ+-_ \\?#")+["%2e","%2E","%2f","%5c","%00","..","/..","../","%c3%a9","%ff"]
checked=0
for _ in range(200000):
    t="/"+"".join(rng.choice(alphabet) for _ in range(rng.randint(0,12)))
    p=clean_path(t)
    if p is None: continue
    checked+=1
    assert '\0' not in p and '\\' not in p and not any(seg=='..' for seg in p.split('/')),(t,p)
    f=fs_path(p); assert f.startswith("/www") and not any(seg=='..' for seg in f.split('/')),(t,f)
print("clean_path: %d kasus tetap + 200000 acak (%d lolos, semuanya aman): lulus"%(len(ok_cases)+len(bad)+4,checked))

from webport import layout, N, H

def expected_styles(text):
    """Implementasi terpisah: gaya yang seharusnya dimiliki tiap karakter non-spasi."""
    out=[]; link=None; head=False; i=0
    while i<len(text):
        c=text[i]; i+=1
        if c=='\x01':
            n=0
            while i<len(text) and text[i]!='\x02':
                if text[i].isdigit(): n=n*10+int(text[i])
                i+=1
            i+=1; link=n
        elif c=='\x03': link=None
        elif c=='\x04': head=True
        elif c=='\x05': head=False
        elif c not in ' \t\n': out.append((c,('L',link) if link is not None else (H if head else N)))
    return out

def rand_text(rng):
    toks=[]
    for _ in range(rng.randint(1,40)):
        k=rng.random()
        if k<0.55: toks.append("".join(rng.choice("abcdefghij") for _ in range(rng.randint(1,24))))
        elif k<0.7: toks.append(" "*rng.randint(1,3))
        elif k<0.78: toks.append("\n")
        elif k<0.86: toks.append("\x01%d\x02"%rng.randint(1,12))
        elif k<0.92: toks.append("\x03")
        elif k<0.96: toks.append("\x04")
        else: toks.append("\x05")
    return "".join(toks)

rng=random.Random(11); runs=0
for _ in range(20000):
    text=rand_text(rng); cols=rng.randint(8,40); lines=layout(text,cols); runs+=1
    # 1) lebar baris
    for ln in lines: assert sum(len(sp[0]) for sp in ln)<=max(cols,8),(text,cols,lines)
    # 2+3) urutan karakter non-spasi dan gayanya sama dengan implementasi terpisah
    flat=[(c,sp[1],li) for li,ln in enumerate(lines) for sp in ln for c in sp[0] if c!=' ']
    exp=expected_styles(text)
    assert [(c,s) for c,s,_ in flat]==exp,("urutan/gaya salah",text,cols)
    # 4) kata <= cols tidak terpotong antar baris
    idx=0; pos=0
    for m in re.finditer(r'[^ \t\n\x01-\x05]+|(?:\x01\d*\x02)|[\x03-\x05]|\n| +', text): pass
    # kelompokkan kata: urutan non-spasi di antara spasi/newline (penanda tidak memutus kata)
    visible=[]  # (char atau None untuk pemisah)
    i=0
    while i<len(text):
        c=text[i]; i+=1
        if c=='\x01':
            while i<len(text) and text[i]!='\x02': i+=1
            i+=1
        elif c in '\x03\x04\x05': pass
        elif c in ' \t\n': visible.append(None)
        else: visible.append(c)
    k=0; word=[]
    for v in visible+[None]:
        if v is None:
            if word and len(word)<=cols:
                ls={flat[k-len(word)+j][2] for j in range(len(word))}
                assert len(ls)==1,("kata terpotong",text,cols,word)
            word=[]
        else: word.append(v); k+=1
print("layout: %d kasus acak (lebar baris, urutan, gaya, kata utuh): lulus"%runs)
assert layout("",20)==[[]]; assert layout("\n\n",20)==[[],[],[]]
assert layout("x"*30,10)==[[["x"*10,N]],[["x"*10,N]],[["x"*10,N]]]
assert layout("aaa bbb ccc",7)==[[["aaa bbb",N]],[["ccc",N]]]

# ===== render rich + layout end-to-end =====
page='''<html><head><title>Uji</title></head><body><h1>Judul   Utama</h1>
<p>Halo <a href="/dok/a.html">tautan satu</a> dan <a href="b.html">dua</a>.</p>
<h2>Sub</h2><p>Akhir <a href="mailto:x@y.z">surel</a></p></body></html>'''
title,text,links=render(page,parse_url("http://example.com/d/"),rich=True)
assert "[1]" not in text and "\x01" in text and "\x03" in text and "\x04" in text, repr(text)
lines=layout(text,80)
vis=[sp for ln in lines for sp in ln]
assert any(sp[0]=="Judul Utama" and sp[1]==H for sp in vis),vis
assert any(sp[0]=="tautan satu" and sp[1]==('L',1) for sp in vis),vis
assert any(sp[0]=="dua" and sp[1]==('L',2) for sp in vis),vis
assert any(sp[0]=="Sub" and sp[1]==H for sp in vis),vis
assert not any(ch in sp[0] for sp in vis for ch in "\x01\x02\x03\x04\x05"),"penanda bocor ke tampilan"
assert links==["http://example.com/dok/a.html","http://example.com/d/b.html"]
_,plain,_=render(page,parse_url("http://example.com/d/"),rich=False)
assert "tautan satu[1]" in plain and "\x01" not in plain
print("render rich + layout end-to-end: lulus")
print("SEMUA UJI PERAMBAN/SERVER LULUS")
