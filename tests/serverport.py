"""Uji logika server (httpd.rs): dekode formulir, escape HTML, buku tamu, pembacaan permintaan bertahap, alur POST->halaman."""
import random, re, html as pyhtml

MAX_BODY=4096
# ===== port dari httpd.rs =====
def content_length(head: bytes):
    for l in head.decode('utf-8','replace').split('\n')[1:]:
        l=l.rstrip('\r')
        if ':' in l:
            k,v=l.split(':',1)
            if k.strip().lower()=='content-length':
                v=v.strip()
                return int(v) if v.isdigit() else None   # Rust parse::<usize>(): hanya digit
    return None

def url_decode(s: str) -> str:
    b=s.encode('utf-8'); out=bytearray(); i=0
    hexd=b'0123456789abcdefABCDEF'
    while i<len(b):
        c=b[i]
        if c==ord('+'): out.append(32); i+=1
        elif c==ord('%') and i+2<len(b) and b[i+1] in hexd and b[i+2] in hexd:
            out.append(int(bytes(b[i+1:i+3]),16)); i+=3
        else: out.append(c); i+=1
    return out.decode('utf-8','replace')

def parse_form(body: str):
    res=[]
    for p in body.split('&'):
        if not p: continue
        k,_,v=p.partition('=')
        res.append((url_decode(k),url_decode(v)))
    return res

def esc(s):
    return s.replace('&','&amp;').replace('<','&lt;').replace('>','&gt;').replace('"','&quot;').replace("'",'&#39;')

def clean_text(s,mx):
    t=''.join(' ' if c in '\t\n\r' else (c if (ord(c)<128 and not (ord(c)<32 or ord(c)==127)) else '?') for c in s)[:mx]
    return t.strip(' ')

def add_entry(existing,nama,pesan):
    n=clean_text(nama,30); m=clean_text(pesan,200)
    if not n and not m: return existing
    if not n: n="Anonim"
    lines=[l for l in existing.split('\n') if l]
    lines.append(n+"\t"+m)
    while len(lines)>100: lines.pop(0)
    while len(lines)>1 and sum(len(l)+1 for l in lines)>16*1024: lines.pop(0)
    return "".join(l+"\n" for l in lines)

def bukutamu_page(data):
    body="<form method=\"post\" action=\"/bukutamu\">"
    anyx=False
    for l in reversed(data.split('\n')):
        if not l: continue
        n,_,m=l.partition('\t'); body+="<p><b>%s</b>: %s</p>\n"%(esc(n),esc(m)); anyx=True
    return body

class Server:
    def __init__(s): s.files={}
    def respond(s,raw: bytes):
        p=raw.find(b"\r\n\r\n")
        head,body=(raw[:p],raw[p+4:]) if p>=0 else (raw,b"")
        line=head.decode('utf-8','replace').split('\n')[0].strip()
        parts=line.split()
        method,target,ver=(parts+["","",""])[:3]
        if not method or not target or not ver.startswith("HTTP/"): return 400,b""
        if method not in("GET","HEAD","POST"): return 405,b""
        path=target.split('#')[0].split('?')[0]
        if method=="POST":
            if path!="/bukutamu": return 405,b""
            want=min(content_length(head) or 0,MAX_BODY)
            form=parse_form(body[:want].decode('utf-8','replace'))
            g=lambda k: next((v for n,v in form if n==k),"")
            old=s.files.get("/www/data/bukutamu.txt","")
            new=add_entry(old,g("nama"),g("pesan"))
            if new!=old: s.files["/www/data/bukutamu.txt"]=new
            return 303,b""
        if path=="/bukutamu": return 200,bukutamu_page(s.files.get("/www/data/bukutamu.txt","")).encode()
        return 404,b""

def need_more(raw: bytes, elapsed_ok=True):
    """Keputusan loop handle(): True = masih menunggu data."""
    p=raw.find(b"\r\n\r\n")
    if p>=0:
        want=min(content_length(raw[:p]) or 0,MAX_BODY)
        return len(raw) < p+4+want
    return len(raw)<=8192


# urlencode (port dari klien peramban) + roundtrip
def urlencode(s):
    out=[]
    for c in s.encode('utf-8'):
        ch=chr(c)
        if ch.isalnum() and c<128 or ch in "-_.~": out.append(ch)
        elif ch==' ': out.append('+')
        else: out.append("%%%02X"%c)
    return "".join(out)
