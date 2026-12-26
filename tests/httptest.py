from webport import *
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
