import subprocess, sys, os, shutil, tempfile
BASE=os.path.dirname(os.path.abspath(__file__))
def runmut(name, fname, old, new, tests=("formtest.py","servertest.py","browsertest.py","httptest.py")):
    d=tempfile.mkdtemp()
    for f in os.listdir(BASE):
        if f.endswith('.py'): shutil.copy(os.path.join(BASE,f),d)
    src=open(os.path.join(d,fname)).read()
    assert old in src, "anchor mutan tidak ada: "+name
    m=src.replace(old,new,1); compile(m,fname,'exec'); open(os.path.join(d,fname),'w').write(m)
    caught=None
    for t in tests:
        r=subprocess.run([sys.executable,t],cwd=d,capture_output=True,text=True,timeout=280)
        if r.returncode!=0: caught=t; break
    shutil.rmtree(d)
    print("%-58s -> %s"%(name,("terdeteksi oleh "+caught) if caught else "LOLOS (tes terlalu longgar!)"))
    return caught is not None
M=[
 ("submit: tombol yang tidak diklik ikut terkirim","formtest.py","or (f['kind']=='submit' and j!=button)",""),
 ("submit: field hidden tidak dikirim","formtest.py","if f['form']!=form or not f['name'] or","if f['form']!=form or not f['name'] or f['kind']=='hidden' or"),
 ("submit: field tanpa nama ikut dikirim","formtest.py","if f['form']!=form or not f['name'] or","if f['form']!=form or"),
 ("submit GET: query lama dipertahankan","formtest.py","base=action.split('#')[0].split('?')[0]","base=action.split('#')[0]"),
 ("submit Enter: tombol pertama diabaikan","formtest.py","button=fi if clicked else next((j for j,f in enumerate(fields) if f['form']==form and f['kind']=='submit'),None)","button=fi if clicked else None"),
 ("focus_next: hidden ikut dikunjungi","formtest.py","fields[j]['kind']!='hidden'","True"),
 ("focus_next: formulir lain ikut dikunjungi","formtest.py","fields[j]['form']==form and","True and"),
 ("field_key: tombol bisa disunting","formtest.py","editable=f['kind'] in('text','password')","editable=True"),
 ("field_key: batas 200 hilang","formtest.py"," and len(f['value'])<200",""),
 ("field_display: sandi tidak disamarkan","formtest.py","\"*\"*len(f['value']) if f['kind']=='password' else f['value']","f['value']"),
 ("render: form tanpa action tidak jatuh ke alamat dokumen","webport.py","if u is None: u=join_url(base,base[2])","pass"),
 ("render: input di luar form tetap didaftarkan","webport.py","if kind is not None and cur_form is not None and len(fields)<MAX_FIELDS:","if kind is not None and len(fields)<MAX_FIELDS:"),
 ("render: batas 40 field hilang","webport.py","if kind is not None and cur_form is not None and len(fields)<MAX_FIELDS:","if kind is not None and cur_form is not None:"),
 ("render: type=button jadi tombol kirim","webport.py",'if ty=="submit" and cur_form is not None','if cur_form is not None'),
 ("render: hidden diberi penanda tampilan","webport.py","if f['kind']=='hidden': return\n    append_collapsed(out,\" \")","append_collapsed(out,\" \")"),
 ("render: isi textarea tidak dibersihkan dari kontrol","webport.py","initial=clean_ctl(decode_entities(html[i:close]))","initial=decode_entities(html[i:close])"),
 ("layout: spasi menempel setelah kata (hapus 'had')","webport.py","            if had: space=False\n","            pass\n"),
 ("layout: widget tidak dipotong ke lebar baris","webport.py","w=min(widths[k] if k<len(widths) else 0,cols)","w=widths[k] if k<len(widths) else 0"),
 ("layout: spasi sebelum widget selalu bergaya widget","webport.py","push_char(lines[-1],' ',prev if word[0][1]==prev else N); st['w']+=1","push_char(lines[-1],' ',word[0][1]); st['w']+=1"),
 ("urlencode: '&' tidak dikodekan","serverport.py","if ch.isalnum() and c<128 or ch in \"-_.~\":","if ch.isalnum() and c<128 or ch in \"-_.~&\":"),
 ("urlencode: spasi jadi %20 bukan +","serverport.py","elif ch==' ': out.append('+')","elif ch==' ': out.append('%20')"),
]
res=[runmut(*m) for m in M]
print("\nmutan terdeteksi: %d/%d"%(sum(res),len(res)))
sys.exit(0 if all(res) else 1)
