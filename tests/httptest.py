import re
# ===== port dari http.rs =====
def parse_url(s):
    s=s.strip()
    if s.startswith("http://"): rest=s[7:]
    elif s.startswith("https://"): raise ValueError("https")
    elif "://" in s: raise ValueError("skema")
    else: rest=s
    i=rest.find('/'); hostport,path=(rest[:i],rest[i:]) if i>=0 else (rest,"/")
    path=path.split('#')[0] or "/"
    if ':' in hostport:
        h,p=hostport.rsplit(':',1)
        if not p.isdigit() or int(p)>65535: raise ValueError("port")
        host,port=h,int(p)
    else: host,port=hostport,80
    if not host: raise ValueError("host kosong")
    return host,port,path
def origin(u): return "http://%s"%u[0] if u[1]==80 else "http://%s:%d"%(u[0],u[1])
def join_url(base,href):
    h=href.strip()
    if not h or h.startswith('#') or any(h.startswith(p) for p in("mailto:","javascript:","tel:","data:")): return None
    h=h.split('#')[0]
    if h.startswith("http://") or h.startswith("https://"): return h
    if h.startswith("//"): return "http://"+h[2:]
    if h.startswith('/'): return origin(base)+h
    bp=base[2].split('?')[0]; k=bp.rfind('/'); d=bp[:k+1] if k>=0 else "/"
    if '?' in h: hp,q=h.split('?',1)
    else: hp,q=h,None
    comb=d+hp; trailing=comb.endswith('/') or comb.endswith("/.") or comb.endswith("/..")
    out=[]
    for seg in comb.split('/'):
        if seg in("","."): continue
        if seg=="..":
            if out: out.pop()
            continue
        out.append(seg)
    p="/"+"/".join(out)
    if trailing and not p.endswith('/'): p+='/'
    if q is not None: p+='?'+q
    return origin(base)+p
def dechunk(raw):
    out=b""; i=0
    while i<len(raw):
        p=raw.find(b"\r\n",i)
        if p<0: break
        try: size=int(raw[i:p].split(b';')[0].strip().decode(),16)
        except ValueError: break
        i=p+2
        if size==0: break
        if i+size>len(raw): out+=raw[i:]; break
        out+=raw[i:i+size]; i+=size+2
    return out

# ===== port dari html.rs =====
def entity(name):
    if name.startswith('#'):
        num=name[1:]
        try: c=int(num[1:],16) if num[:1] in 'xX' else int(num)
        except ValueError: return None
        return {160:" ",169:"(c)",8211:"-",8212:"-",8216:"'",8217:"'",8220:'"',8221:'"',8226:"*",8230:"..."}.get(c, chr(c) if 32<=c<=126 else "?")
    m={"amp":"&","lt":"<","gt":">","quot":'"',"apos":"'","nbsp":" ","copy":"(c)","reg":"(R)","mdash":"-","ndash":"-","hellip":"...","laquo":"<<","raquo":">>","bull":"*","middot":"*","lsquo":"'","rsquo":"'","ldquo":'"',"rdquo":'"'}
    return m.get(name)
def decode_entities(s):
    out=[]; i=0
    while i<len(s):
        if s[i]=='&':
            e=s.find(';',i)
            end=e-i if e>=0 else -1
            if 1<end<=9:
                r=entity(s[i+1:i+end])
                if r is not None: out.append(r); i+=end+1; continue
        out.append(s[i]); i+=1
    return ''.join(out)
def attr(tag,name):
    low=tag.lower(); pat=name+"="; frm=0
    while True:
        p=low.find(pat,frm)
        if p<0: return None
        if p==0 or low[p-1].isspace():
            v=tag[p+len(pat):].lstrip()
            if not v: return None
            if v[0] in('"',"'"):
                inner=v[1:]; k=inner.find(v[0]); return inner[:k if k>=0 else len(inner)]
            m=re.search(r'[\s>]',v); return v[:m.start() if m else len(v)]
        frm=p+1
def newline(out,n):
    t=''.join(out)
    if not t: return
    have=len(t)-len(t.rstrip('\n'))
    out.append('\n'*max(n-have,0))
def cur(out): return ''.join(out)
def append_collapsed(out,s):
    for c in s:
        t=cur(out)
        if c.isspace():
            if t and not t.endswith(' ') and not t.endswith('\n'): out.append(' ')
        else: out.append(c)
def render(html,base):
    low=html.lower(); n=len(html); out=[]; title=[]; links=[]; open_links=[]; in_pre=in_title=False; i=0
    while i<n:
        if html[i]=='<':
            if low.startswith("<!--",i):
                p=low.find("-->",i); i=n if p<0 else p+3; continue
            rel=low.find('>',i)
            if rel<0: break
            end=rel; tag_raw=html[i+1:end]; tag_low=low[i+1:end]; i=end+1
            closing=tag_low.startswith('/'); name=re.match(r'[a-z0-9]*',tag_low.lstrip('/')).group(0)
            if name in("script","style") and not closing:
                p=low.find("</"+name,i)
                if p<0: i=n
                else:
                    q=low.find('>',p); i=n if q<0 else q+1
            elif name=="title": in_title=not closing
            elif name=="br": out.append('\n')
            elif name in("p","table","h1","h2","h3","h4","h5","h6","blockquote"): newline(out,2)
            elif name in("div","tr","ul","ol","section","article","header","footer","nav","form","main","dl","dt","dd"): newline(out,1)
            elif name=="li" and not closing: newline(out,1); out.append("* ")
            elif name=="hr": newline(out,1); out.append("--------------------\n")
            elif name=="pre": in_pre=not closing; newline(out,1)
            elif name in("td","th") and not closing:
                t=cur(out)
                if t and not t.endswith('\n'): out.append(" | ")
            elif name=="a":
                if not closing:
                    h=attr(tag_raw,"href"); u=join_url(base,decode_entities(h)) if h is not None else None
                    if u and len(links)<60: links.append(u); open_links.append(len(links))
                    else: open_links.append(0)
                elif open_links:
                    k=open_links.pop()
                    if k>0: out.append("[%d]"%k)
            elif name=="img":
                alt=attr(tag_raw,"alt")
                if alt: out.append("[gambar: %s]"%decode_entities(alt))
        else:
            j=html.find('<',i); j=n if j<0 else j
            chunk=decode_entities(html[i:j])
            if in_title: append_collapsed(title,chunk)
            elif in_pre: out.append(chunk)
            else: append_collapsed(out,chunk)
            i=j
    text=[]; blank=0
    for line in cur(out).split('\n'):
        l=line.rstrip()
        if not l.strip():
            blank+=1
            if blank>1: continue
        else: blank=0
        text.append(l)
    return cur(title).strip(), '\n'.join(text).strip('\n'), links

# ===== uji =====
def T(a,b,msg=""):
    assert a==b, "%s: diharapkan %r, dapat %r"%(msg,b,a)

T(parse_url("example.com"),("example.com",80,"/"))
T(parse_url("http://h:8000/p#frag"),("h",8000,"/p"))
T(parse_url("10.0.2.2:8000"),("10.0.2.2",8000,"/"))
T(parse_url("http://a.b/x?y=1&z=2"),("a.b",80,"/x?y=1&z=2"))
for bad in("https://x.com","ftp://x","http://","http://h:99999/"):
    try: parse_url(bad); raise SystemExit("seharusnya gagal: "+bad)
    except ValueError: pass

b=parse_url("http://example.com/a/b/page.html?x=1")
cases={"c.html":"http://example.com/a/b/c.html","../x":"http://example.com/a/x","./y?z=1":"http://example.com/a/b/y?z=1",
 "/root":"http://example.com/root","//cdn.example.org/lib.js":"http://cdn.example.org/lib.js","#top":None,"mailto:a@b.c":None,
 "javascript:void(0)":None,"http://other.org/p":"http://other.org/p","sub/":"http://example.com/a/b/sub/","../../../x":"http://example.com/x",
 "?page=2":"http://example.com/a/b/?page=2","x#frag":"http://example.com/a/b/x"}
for h,exp in cases.items(): T(join_url(b,h),exp,"join "+h)
T(join_url(parse_url("http://h:8080/"),"a"),"http://h:8080/a")
print("URL: parse + join lulus (%d kasus)"%(len(cases)+6))

T(dechunk(b"4\r\nWiki\r\n5\r\npedia\r\nE\r\n in\r\n\r\nchunks.\r\n0\r\n\r\n"),b"Wikipedia in\r\n\r\nchunks.")  # chunk E = 14 byte: \" in\\r\\n\\r\\nchunks.\"
T(dechunk(b"4;ext=1\r\nabcd\r\n0\r\n\r\n"),b"abcd")
T(dechunk(b"A\r\n0123456789\r\n3\r\nab"),b"0123456789ab")      # terpotong: ambil yang ada
T(dechunk(b"zz\r\nabc"),b"")                                    # ukuran tidak valid
print("dechunk lulus")

T(decode_entities("a &amp; b &lt;c&gt; &quot;d&quot; &#39;e&#39; &#x41; &#8217; &unknown; & x &copy;"),"a & b <c> \"d\" 'e' A ' &unknown; & x (c)")
T(decode_entities("AT&T; &amp"),"AT&T; &amp")                 # tanpa ';' yang sah: biarkan
print("entitas lulus")

page='''<!DOCTYPE html><html><head><title> Halaman  &amp; Uji </title><style>p{color:red} a>b{}</style>
<script>if (a < b && c > d) { document.write("<p>jangan tampil</p>"); }</script></head>
<body><!-- komentar <p>tersembunyi</p> --><h1>Judul   Utama</h1>
<p>Halo   <b>dunia</b>, ini <a href="/dok/a.html">tautan satu</a> dan <a href='b.html' class=x>dua</a>.</p>
<ul><li>Satu</li><li>Dua &mdash; <a href="#top">anchor</a></li></ul>
<pre>baris1
  baris2</pre><img src="x.png" alt="logo &amp; ikon"><hr><table><tr><td>A</td><td>B</td></tr></table>
<a href="mailto:x@y.z">surel</a><a href="http://lain.org/">lain</a></body></html>'''
title,text,links=render(page,parse_url("http://example.com/d/"))
T(title,"Halaman & Uji")
assert "jangan tampil" not in text and "tersembunyi" not in text and "color:red" not in text, text
assert "Judul Utama" in text and "Halo dunia, ini tautan satu[1] dan dua[2]." in text, text
assert "* Satu" in text and "* Dua - anchor" in text, text
assert "baris1\n  baris2" in text, text
assert "[gambar: logo & ikon]" in text and "--------------------" in text and "A | B" in text, text
assert "surel" in text and "lain[3]" in text and "surel[" not in text, text
T(links,["http://example.com/dok/a.html","http://example.com/d/b.html","http://lain.org/"])
assert "\n\n\n" not in text
print("penyaji HTML lulus; keluaran:\n"+"\n".join("   | "+l for l in text.split("\n")))
print("SEMUA UJI LAPISAN HTTP/HTML LULUS")
