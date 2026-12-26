"""Uji formulir: penyaji HTML (form/input/textarea/button/select), widget di tata letak, fokus/Tab/Enter, pembentukan permintaan
GET/POST, dan ALUR PENUH klien<->server memakai halaman buku tamu yang diambil langsung dari httpd.rs."""
import random, re
from webport import render_full, layout, parse_url, N, H
from serverport import Server, esc, urlencode, parse_form

# ---------- port dari apps.rs: submit / focus_next / field_key / field_display ----------
def build_body(fields,form,button):
    parts=[]
    for j,f in enumerate(fields):
        if f['form']!=form or not f['name'] or (f['kind']=='submit' and j!=button): continue
        parts.append(urlencode(f['name'])+'='+urlencode(f['value']))
    return '&'.join(parts)

def submit(fields,forms,fi,clicked):
    form=fields[fi]['form']
    button=fi if clicked else next((j for j,f in enumerate(fields) if f['form']==form and f['kind']=='submit'),None)
    body=build_body(fields,form,button)
    action,post=forms[form]
    if not action: return None
    if post: return ("POST",action,body)
    base=action.split('#')[0].split('?')[0]
    return ("GET",base+'?'+body if body else base,None)

def focus_next(fields,fi):
    n=len(fields); form=fields[fi]['form']
    for step in range(1,n):
        j=(fi+step)%n
        if fields[j]['form']==form and fields[j]['kind']!='hidden': return j
    return fi

def field_key(fields,fi,k):
    f=fields[fi]; editable=f['kind'] in('text','password')
    if k=='\b' and editable: f['value']=f['value'][:-1]
    elif editable and len(k)==1 and 32<=ord(k)<127 and len(f['value'])<200: f['value']+=k
    return f

def field_display(f,mx):
    v="*"*len(f['value']) if f['kind']=='password' else f['value']
    return v[len(v)-mx:] if len(v)>mx else v

def widths_labels(fields):
    w=[0 if f['kind']=='hidden' else (len(f['label'])+2 if f['kind']=='submit' else f['size']) for f in fields]
    l=[f['label'] if f['kind']=='submit' else "" for f in fields]
    return w,l

def hit(line,col):
    c0=0
    for sp in line:
        n=len(sp[0])
        if c0<=col<c0+n: return sp[1]
        c0+=n
    return None

BASE=parse_url("http://localhost:8080/bukutamu")

# ================= 1) penyaji: kasus tetap =================
page='''<html><body><form action="/cari" method="GET"><p>Cari: <input type="text" name="q" size="12" value="a&amp;b">
<input type="hidden" name="h" value="1"><input type=password name=pw>
<input type="checkbox" name="c"> <select name=s><option>x</option></select>
<textarea name="t" cols="30">
 isi
awal </textarea>
<input type="submit" value="Cari"> <button name="b" value="v2" type="submit"><b>Tombol</b> <i>dua</i></button>
<button type="button">tidak</button><input type="image" src=x></p></form>
<form method=POST><input name=n2></form><input name=di_luar></body></html>'''
t,x,l,forms,fields=render_full(page,parse_url("http://h:81/d/p.html?old=1"),rich=True)
assert forms==[("http://h:81/cari",False),("http://h:81/d/p.html?old=1",True)],forms   # tanpa action: alamat dokumen
kinds=[(f['name'],f['kind'],f['value'],f['label'],f['size'],f['form']) for f in fields]
assert kinds==[("q","text","a&b","",12,0),("h","hidden","1","",20,0),("pw","password","","",20,0),("t","text","isi awal","",30,0),
               ("","submit","Cari","Cari",20,0),("b","submit","v2","Tombol dua",0,0),("n2","text","","",20,1)],kinds
assert "\x06" in x and x.count("\x06")==6 and "\x060\x07" in x and "\x061\x07" not in x   # hidden tak punya penanda
assert "[kolom checkbox belum didukung]" in x and "[pilihan belum didukung]" in x
assert "di_luar" not in [f["name"] for f in fields]          # <input> di luar <form> tidak didaftarkan
assert x.count("tidak")==0                                       # <button type=button> tidak menjadi tombol kirim
t2,x2,l2,f2,fl2=render_full(page,parse_url("http://h:81/d/p.html?old=1"),rich=False)
assert "[kolom: q]" in x2 and "[tombol: Cari]" in x2 and "[tombol: Tombol dua]" in x2 and "\x06" not in x2
# batas jumlah
many="<form>"+"".join('<input name=f%d>'%i for i in range(60))+"</form>"
_,_,_,fm,fx=render_full(many,BASE,True); assert len(fx)==40 and len(fm)==1
assert len(render_full("".join("<form action=/a%d></form>"%i for i in range(12)),BASE,True)[3])==8
# tag tak lengkap tidak membuat render macet / error
for bad in ("<form><textarea>tanpa penutup","<form><button>tanpa penutup","<form><select><option>x","<form><input","<form action='x"):
    render_full(bad,BASE,True)
print("penyaji formulir (kasus tetap, batas, tag tak lengkap): lulus")

# ================= 2) widget di tata letak: properti acak =================
rng=random.Random(21); runs=0
def expected_tokens(text,widths,cols):
    toks=[]; i=0
    while i<len(text):
        c=text[i]; i+=1
        if c=='\x06':
            k=0
            while i<len(text):
                d=text[i]; i+=1
                if d=='\x07': break
                if d.isdigit(): k=k*10+int(d)
            w=min(widths[k] if k<len(widths) else 0,cols)
            if w>0: toks.append(('W',k,w))
        elif c=='\x01':
            while i<len(text) and text[i]!='\x02': i+=1
            i+=1
        elif c in '\x03\x04\x05' or c in ' \t\n': pass
        else: toks.append(('C',c))
    return toks
for _ in range(20000):
    m=rng.randint(1,5); widths=[rng.choice([0,4,8,20,44,70]) for _ in range(m)]
    labels=[("OK" if rng.random()<.5 else "Kirim saja") if w>0 and rng.random()<.4 else "" for w in widths]
    widths=[(len(labels[i])+2 if labels[i] else widths[i]) for i in range(m)]
    toks=[]; unused=list(range(m))      # tiap kolom muncul paling banyak sekali, seperti di HTML asli
    for _ in range(rng.randint(1,25)):
        r=rng.random()
        if r<.45: toks.append("".join(rng.choice("abcdefg") for _ in range(rng.randint(1,15))))
        elif r<.6: toks.append(" "*rng.randint(1,2))
        elif r<.68: toks.append("\n")
        elif r<.9:
            if unused: toks.append("\x06%d\x07"%unused.pop(rng.randrange(len(unused))))
        elif r<.95: toks.append("\x01%d\x02"%rng.randint(1,4))
        else: toks.append("\x03")
    text="".join(toks); cols=rng.randint(8,60); lines=layout(text,cols,widths,labels); runs+=1
    ce=max(cols,8)
    for ln in lines: assert sum(len(sp[0]) for sp in ln)<=ce,(text,cols,lines)
    got=[]
    for ln in lines:
        for sp in ln:
            if isinstance(sp[1],tuple) and sp[1][0] in('I','B'):
                k=sp[1][1]; got.append(('W',k,len(sp[0])))
                if sp[1][0]=='I': assert sp[0]==" "*len(sp[0])
                else: assert sp[0]==(" %s "%labels[k])[:len(sp[0])]
            else:
                got.extend(('C',c) for c in sp[0] if c!=' ')
    assert got==expected_tokens(text,widths,ce),("urutan/utuh widget salah",text,cols,widths,labels)
    # uji klik (port hit-test Browser::click): tiap kolom di dalam widget -> gaya widget itu; kolom tepat di luarnya -> bukan
    for ln in lines:
        c0=0
        for sp in ln:
            n=len(sp[0])
            if isinstance(sp[1],tuple) and sp[1][0] in('I','B'):
                for col in range(c0,c0+n): assert hit(ln,col)==sp[1],(ln,col)
                assert hit(ln,c0+n)!=sp[1] and (c0==0 or hit(ln,c0-1)!=sp[1])
            c0+=n
print("widget di tata letak: %d kasus acak (lebar, utuh satu span, urutan, isi tombol): lulus"%runs)

# spasi di sekitar widget: menempel kalau di sumber menempel, berjarak kalau di sumber ada spasi
W6=[6]; L0=[""]
assert layout("x ab\x060\x07",40,W6,L0)==[[['x ab',N],['      ',('I',0)]]]
assert layout("ab \x060\x07",40,W6,L0)==[[['ab ',N],['      ',('I',0)]]]
assert layout("\x060\x07x",40,W6,L0)==[[['      ',('I',0)],['x',N]]]
assert layout("\x060\x07 x",40,W6,L0)==[[['      ',('I',0)],[' x',N]]]
assert layout("Nama: \x060\x07\nPesan: \x061\x07",40,[6,8],["",""])==[[['Nama: ',N],['      ',('I',0)]],[['Pesan: ',N],['        ',('I',1)]]]
assert layout("\x060\x07\x061\x07",40,[4,4],["","OK"])==[[['    ',('I',0)],[' OK ',('B',1)]]]
assert layout("a\x060\x07",8,[20],[""])==[[['a',N]],[['        ',('I',0)]]]         # widget lebih lebar dari baris: dipotong sebesar baris dan pindah baris
assert layout("\x060\x07",40,[0],[""])==[[]]                                       # lebar 0 (hidden): tidak digambar

# ================= 3) pengiriman, Tab, penyuntingan =================
F=lambda form,name,kind,value="",label="",size=20: dict(form=form,name=name,kind=kind,value=value,label=label,size=size)
fields=[F(0,"q","text","a b&c"),F(0,"h","hidden","1"),F(0,"go","submit","Cari","Cari"),F(0,"other","submit","Lain","Lain"),F(1,"z","text","zz"),F(1,"","submit","Kirim","Kirim")]
forms=[("http://h/x?old=1#frag",False),("http://h/y",True)]
assert submit(fields,forms,2,True)==("GET","http://h/x?q=a+b%26c&h=1&go=Cari",None)
assert submit(fields,forms,3,True)==("GET","http://h/x?q=a+b%26c&h=1&other=Lain",None)       # hanya tombol yang diklik ikut terkirim
assert submit(fields,forms,0,False)==("GET","http://h/x?q=a+b%26c&h=1&go=Cari",None)          # Enter di kolom isian = tombol pertama
assert submit(fields,forms,4,False)==("POST","http://h/y","z=zz")                                # tombol tanpa nama tidak ikut
assert submit(fields,forms,5,True)==("POST","http://h/y","z=zz")
assert submit([F(0,"","text","x"),F(0,"","submit","K","K")],[("http://h/p?a=1",False)],1,True)==("GET","http://h/p",None)  # tanpa data: query lama dibuang
assert submit([F(0,"a","text","1")],[("",True)],0,False) is None                                  # tanpa alamat tujuan
assert focus_next(fields,0)==2 and focus_next(fields,2)==3 and focus_next(fields,3)==0 and focus_next(fields,4)==5 and focus_next(fields,5)==4
assert focus_next([F(0,"a","text")],0)==0
f=F(0,"p","password")
for ch in "rahasia!": field_key([f],0,ch)
field_key([f],0,'\b'); assert f['value']=="rahasia" and field_display(f,20)=="*******" and field_display(F(0,"a","text","abcdefghij"),4)=="ghij"
g=F(0,"s","submit","K","K")
field_key([g],0,'x'); assert g['value']=="K"            # tombol tidak bisa disunting: periksa SETELAH tiap aksi (mengetik lalu backspace bisa saling membatalkan)
field_key([g],0,'\b'); assert g['value']=="K"
pw=F(0,"p","password","ab"); field_key([pw],0,'c'); assert pw['value']=="abc" and field_display(pw,9)=="***"
h=F(0,"t","text"); [field_key([h],0,'a') for _ in range(300)]; assert len(h['value'])==200
field_key([h],0,'\x07'); field_key([h],0,'\u00e9'); assert len(h['value'])==200                       # kontrol dan non-ASCII ditolak
print("pengiriman/Tab/penyuntingan: lulus")

# ================= 4) ALUR PENUH: halaman buku tamu ASLI dari httpd.rs -> isi -> kirim -> server -> halaman baru =================
import os
src=open(os.path.join(os.path.dirname(os.path.abspath(__file__)),'..','kernel','src','httpd.rs')).read()
lit=re.search(r'fn bukutamu_page\(\).*?let mut body = String::from\(\s*"((?:[^"\\]|\\.)*)"',src,re.S).group(1)
def rust_unescape(s):
    out=[]; i=0
    while i<len(s):
        c=s[i]
        if c=='\\':
            d=s[i+1]
            if d=='\n':
                i+=2
                while i<len(s) and s[i] in ' \t\n\r': i+=1
                continue
            out.append({'n':'\n','"':'"','\\':'\\','t':'\t',"'":"'"}[d]); i+=2
        else: out.append(c); i+=1
    return "".join(out)
head=rust_unescape(lit)
assert "<form method=\"post\" action=\"/bukutamu\">" in head and "<textarea" in head
def page_of(sv):
    data=sv.files.get("/www/data/bukutamu.txt","")
    body=head; anyx=False
    for l in reversed(data.split('\n')):
        if not l: continue
        n,_,m=l.partition('\t'); body+="<p><b>%s</b>: %s</p>\n"%(esc(n),esc(m)); anyx=True
    if not anyx: body+="<p>(belum ada pesan)</p>\n"
    return body+"<p><a href=\"/\">Beranda</a></p></body></html>\n"
def open_page(sv):
    t,x,l,fm,fx=render_full(page_of(sv),BASE,True); w,lb=widths_labels(fx); return t,x,fm,fx,layout(x,80,w,lb)
def kirim(sv,nama,pesan):
    t,x,fm,fx,lines=open_page(sv)
    assert fm==[("http://localhost:8080/bukutamu",True)] and [(f['name'],f['kind']) for f in fx]==[("nama","text"),("pesan","text"),("","submit")]
    [field_key(fx,0,c) for c in nama]; [field_key(fx,1,c) for c in pesan]
    meth,url,body=submit(fx,fm,2,True)                       # klik tombol Kirim
    assert meth=="POST" and url=="http://localhost:8080/bukutamu"
    b=body.encode(); code,_=sv.respond(b"POST /bukutamu HTTP/1.1\r\nHost: localhost:8080\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: %d\r\n\r\n"%len(b)+b)
    assert code==303                                         # klien lalu GET /bukutamu (Post/Redirect/Get)
sv=Server()
t,x,fm,fx,lines=open_page(sv)
vis="\n".join("".join(sp[0] for sp in ln) for ln in lines)
assert "Buku Tamu" in vis and "(belum ada pesan)" in vis and "Pesan:" in vis and " Kirim " in vis
assert any(sp[1]==('I',0) and len(sp[0])==24 for ln in lines for sp in ln) and any(sp[1]==('I',1) and len(sp[0])==44 for ln in lines for sp in ln)
kirim(sv,"Budi","Halo dunia! 100% & <seru>")
t,x,fm,fx,lines=open_page(sv); vis="\n".join("".join(sp[0] for sp in ln) for ln in lines)
assert "Budi: Halo dunia! 100% & <seru>" in vis,vis                              # tampil sebagai TEKS, persis seperti diketik
assert len(fm)==1 and len(fx)==3
kirim(sv,"Ani","pesan kedua")
t,x,fm,fx,lines=open_page(sv); vis=[ "".join(sp[0] for sp in ln) for ln in lines]
ia=next(i for i,v in enumerate(vis) if "Ani: pesan kedua" in v); ib=next(i for i,v in enumerate(vis) if "Budi: Halo" in v); assert ia<ib   # terbaru di atas
# serangan penyuntikan: pesan berisi HTML yang mencoba menambah formulir/kolom tidak boleh menambah widget
kirim(sv,'</form><form action="http://evil/"><input name=x>','<input type=hidden name=pwned value=1><script>alert(1)</script>')
t,x,fm,fx,lines=open_page(sv)
assert len(fm)==1 and len(fx)==3 and "evil" not in str(fm) and "pwned" not in str(fx),(fm,fx)
assert "<script>alert(1)</script>" in "\n".join("".join(sp[0] for sp in ln) for ln in lines)
print("ALUR PENUH klien<->server (halaman asli httpd.rs): lulus (urutan, teks apa adanya, tahan injeksi)")
print("SEMUA UJI FORMULIR LULUS")
