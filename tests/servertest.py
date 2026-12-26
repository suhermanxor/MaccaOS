from serverport import *
# ===== uji =====
# content_length
assert content_length(b"POST / HTTP/1.1\r\nContent-Length: 12")==12
assert content_length(b"POST / HTTP/1.1\r\ncontent-length:12\r\nX: y")==12
assert content_length(b"POST / HTTP/1.1\r\nHost: a")is None
assert content_length(b"POST / HTTP/1.1\r\nContent-Length: abc")is None
assert content_length(b"POST / HTTP/1.1\r\nContent-Length: -5")is None
assert content_length(b"POST / HTTP/1.1\r\nContent-Length: 5\r\nContent-Length: 9")==5

# url_decode / parse_form kasus tetap
assert url_decode("a+b%20c%2Bd")=="a b c+d"
assert url_decode("%41%zz%4")=="A%zz%4" and url_decode("100%")=="100%" and url_decode("%")=="%" and url_decode("%4")=="%4"
assert url_decode("%e2%82%ac")=="\u20ac"
assert parse_form("a=1&b=&c&=x&d=%zz&e=%41%2B+%20")==[("a","1"),("b",""),("c",""),("","x"),("d","%zz"),("e","A+  ")]
assert parse_form("")==[] and parse_form("&&")==[]
assert parse_form("a=b=c")==[("a","b=c")]

# urlencode (port dari klien peramban) + roundtrip
from serverport import urlencode
rng=random.Random(5)
for _ in range(20000):
    pairs=[("".join(chr(rng.choice([rng.randint(32,126),rng.randint(160,900),9,10])) for _ in range(rng.randint(0,12))),
            "".join(chr(rng.choice([rng.randint(32,126),rng.randint(160,900),10,13])) for _ in range(rng.randint(0,20)))) for _ in range(rng.randint(1,4))]
    body="&".join(urlencode(k)+"="+urlencode(v) for k,v in pairs)
    assert parse_form(body)==pairs,(pairs,body)
print("url_decode/parse_form/urlencode: lulus (20000 roundtrip acak)")

# esc: properti
for _ in range(20000):
    t="".join(rng.choice("ab <>&\"'/;#x1\n\u00e9") for _ in range(rng.randint(0,25)))
    e=esc(t)
    assert not any(ch in e for ch in "<>\"'"),(t,e)
    assert all(re.match(r"(amp|lt|gt|quot|#39);",e[i+1:]) for i,ch in enumerate(e) if ch=='&'),(t,e)
    assert pyhtml.unescape(e)==t,(t,e)
print("esc: lulus (tidak ada <>\"' mentah; &-entity sah; balik ke asal)")

# clean_text + add_entry
assert clean_text("  a\tb\nc\r d  ",30)=="a b c  d"
assert clean_text("caf\u00e9 \u20ac",30)=="caf? ?"
assert clean_text("x"*500,200)=="x"*200 and clean_text("\x00\x07a",30)=="??a"
ex=""
for i in range(250): ex=add_entry(ex,"n%d"%i,"pesan %d"%i)
ls=ex.split('\n')[:-1]
assert len(ls)==100 and ls[-1]=="n249\tpesan 249" and ls[0]=="n150\tpesan 150",(len(ls),ls[0],ls[-1])
big=""
for i in range(100): big=add_entry(big,"N"*30,"M"*200)   # 100 x 232 byte < 16 KiB
assert len(big)<=16*1024
assert add_entry("a\tb\n"," \t ","  ")=="a\tb\n"            # kosong semua -> tidak berubah
assert add_entry("","","hai")=="Anonim\thai\n"
for _ in range(3000):
    ex=""
    for _ in range(rng.randint(1,30)):
        ex=add_entry(ex,"".join(chr(rng.randint(0,300)) for _ in range(rng.randint(0,40))),"".join(chr(rng.randint(0,300)) for _ in range(rng.randint(0,250))))
    for l in ex.split('\n')[:-1]: assert l.count('\t')==1 and all(32<=ord(c)<127 or c=='\t' for c in l),repr(l)
    assert len(ex)<=16*1024 and len(ex.split('\n'))-1<=100
print("clean_text/add_entry: lulus (maks 100 entri, <=16 KiB, satu TAB per baris, ASCII)")

# pembacaan permintaan bertahap: berhenti persis saat header+badan lengkap, apa pun pemecahan paketnya
for _ in range(3000):
    body=bytes(rng.choice(b"abc=&%+0123456789") for _ in range(rng.randint(0,300)))
    req=b"POST /bukutamu HTTP/1.1\r\nHost: x\r\nContent-Length: %d\r\n\r\n"%len(body)+body
    cuts=sorted(rng.sample(range(1,len(req)),min(len(req)-1,rng.randint(0,8))))+[len(req)]
    raw=b""; prev=0
    for c in cuts:
        raw+=req[prev:c]; prev=c
        if not need_more(raw): break
    p=raw.find(b"\r\n\r\n"); assert p>=0 and raw[p+4:]==body,("badan tidak lengkap",len(body),len(raw))
    if prev<len(req): assert len(raw)>=p+4+len(body)
# badan lebih besar dari MAX_BODY: berhenti setelah MAX_BODY, tidak menunggu selamanya
req=b"POST /bukutamu HTTP/1.1\r\nContent-Length: 99999\r\n\r\n"+b"a"*MAX_BODY
assert not need_more(req)
print("pembacaan permintaan bertahap: lulus (3000 pemecahan acak + batas MAX_BODY)")

# alur penuh POST -> GET, termasuk XSS dan byte ekstra setelah badan
sv=Server()
def post(path,body,extra=b"",cl=None):
    b=body.encode()
    return sv.respond(b"POST %s HTTP/1.1\r\nContent-Length: %d\r\n\r\n"%(path.encode(),len(b) if cl is None else cl)+b+extra)
assert post("/bukutamu","nama=Budi&pesan=Halo+dunia")[0]==303
code,page=sv.respond(b"GET /bukutamu HTTP/1.1\r\n\r\n")
assert code==200 and b"<b>Budi</b>: Halo dunia" in page
assert post("/bukutamu","nama=%3Cscript%3Ealert(1)%3C%2Fscript%3E&pesan=%3Cb%3Etebal%3C%2Fb%3E+%26+%22q%22")[0]==303
code,page=sv.respond(b"GET /bukutamu HTTP/1.1\r\n\r\n")
assert b"<script>" not in page and b"&lt;script&gt;alert(1)&lt;/script&gt;" in page and b"&lt;b&gt;tebal&lt;/b&gt; &amp; &quot;q&quot;" in page
assert page.index(b"script")<page.index(b"Budi")            # terbaru di atas
n_before=len(sv.files["/www/data/bukutamu.txt"])
assert post("/bukutamu","nama=Ani&pesan=ok",extra=b"&nama=Pembobol&pesan=curang")[0]==303
last=sv.files["/www/data/bukutamu.txt"].split('\n')[-2]
assert last=="Ani\tok" and "Pembobol" not in sv.files["/www/data/bukutamu.txt"],last
# byte ekstra ditempel LANGSUNG di ujung nilai terakhir (tanpa pemisah): pembacaan harus berhenti tepat di Content-Length
assert post("/bukutamu","nama=Cici&pesan=ok",extra=b"EXTRA")[0]==303
assert sv.files["/www/data/bukutamu.txt"].split('\n')[-2]=="Cici\tok",sv.files["/www/data/bukutamu.txt"].split('\n')[-2]
assert post("/bukutamu","nama=&pesan=")[0]==303 and len(sv.files["/www/data/bukutamu.txt"])>n_before   # kosong: tidak menambah
cnt=sv.files["/www/data/bukutamu.txt"].count('\n'); post("/bukutamu","nama=&pesan="); assert sv.files["/www/data/bukutamu.txt"].count('\n')==cnt
assert post("/index.html","x=1")[0]==405 and post("/","x=1")[0]==405
assert sv.respond(b"PUT /bukutamu HTTP/1.1\r\n\r\n")[0]==405 and sv.respond(b"")[0]==400 and sv.respond(b"POST /bukutamu\r\n\r\n")[0]==400
print("alur POST->GET buku tamu: lulus (XSS di-escape, byte ekstra diabaikan, 405/400 benar)")
print("SEMUA UJI SERVER LULUS")
