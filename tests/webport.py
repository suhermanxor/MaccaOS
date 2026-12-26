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
def _render(html,base,rich=False):
    low=html.lower(); n=len(html); out=[]; title=[]; links=[]; open_links=[]; in_pre=in_title=False; i=0; forms=[]; fields=[]; cur_form=None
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
            elif name in("h1","h2","h3","h4","h5","h6"):
                newline(out,2)
                if rich: out.append('\x05' if closing else '\x04')
            elif name in("p","table","blockquote"): newline(out,2)
            elif name=="form":
                newline(out,1)
                if not closing:
                    if len(forms)<8:
                        a=attr(tag_raw,"action"); u=None
                        if a is not None and a.strip(): u=join_url(base,decode_entities(a))
                        if u is None: u=join_url(base,base[2])
                        m=attr(tag_raw,"method"); post=m is not None and m.strip().lower()=="post"
                        forms.append((u or "",post)); cur_form=len(forms)-1
                else: cur_form=None
            elif name=="input":
                ty=(attr(tag_raw,"type") or "").strip().lower()
                kind={"hidden":"hidden","submit":"submit","password":"password"}.get(ty,"text" if ty in("","text","search","email","url","tel","number") else None)
                if kind is not None and cur_form is not None and len(fields)<MAX_FIELDS:
                    nm=clean_ctl(decode_entities(attr(tag_raw,"name") or "")); val=clean_ctl(decode_entities(attr(tag_raw,"value") or ""))
                    sz=attr(tag_raw,"size"); sz=int(sz.strip()) if sz is not None and sz.strip().isdigit() else 20; sz=max(4,min(60,sz))
                    if kind=="submit":
                        v=val if val else "Kirim"; val=v; label=v
                    else: label=""
                    add_field(out,fields,dict(form=cur_form,name=nm,kind=kind,value=val,label=label,size=sz),rich)
                elif kind is None and ty not in("button","reset","image"):
                    out.append("[kolom %s belum didukung]"%ty)
            elif name=="textarea" and not closing:
                close=low.find("</textarea",i); close=n if close<0 else close
                initial=clean_ctl(decode_entities(html[i:close]))
                q=low.find('>',close); i=n if q<0 else q+1
                if cur_form is not None and len(fields)<MAX_FIELDS:
                    nm=clean_ctl(decode_entities(attr(tag_raw,"name") or ""))
                    sz=attr(tag_raw,"cols"); sz=int(sz.strip()) if sz is not None and sz.strip().isdigit() else 40; sz=max(8,min(60,sz))
                    add_field(out,fields,dict(form=cur_form,name=nm,kind="text",value=initial.strip(),label="",size=sz),rich)
            elif name=="button" and not closing:
                close=low.find("</button",i); close=n if close<0 else close
                inner=strip_tags(html[i:close])
                q=low.find('>',close); i=n if q<0 else q+1
                ty=(attr(tag_raw,"type") or "submit").strip().lower()
                if ty=="submit" and cur_form is not None and len(fields)<MAX_FIELDS:
                    label=inner if inner else "Kirim"
                    v=attr(tag_raw,"value"); val=clean_ctl(decode_entities(v)) if v is not None else label
                    nm=clean_ctl(decode_entities(attr(tag_raw,"name") or ""))
                    add_field(out,fields,dict(form=cur_form,name=nm,kind="submit",value=val,label=label,size=0),rich)
            elif name=="select" and not closing:
                close=low.find("</select",i); close=n if close<0 else close
                q=low.find('>',close); i=n if q<0 else q+1
                out.append("[pilihan belum didukung]")
            elif name in("div","tr","ul","ol","section","article","header","footer","nav","main","dl","dt","dd"): newline(out,1)
            elif name=="li" and not closing: newline(out,1); out.append("* ")
            elif name=="hr": newline(out,1); out.append("--------------------\n")
            elif name=="pre": in_pre=not closing; newline(out,1)
            elif name in("td","th") and not closing:
                t=cur(out)
                if t and not t.endswith('\n'): out.append(" | ")
            elif name=="a":
                if not closing:
                    h=attr(tag_raw,"href"); u=join_url(base,decode_entities(h)) if h is not None else None
                    if u and len(links)<60:
                        links.append(u); open_links.append(len(links))
                        if rich: out.append('\x01%d\x02'%len(links))
                    else: open_links.append(0)
                elif open_links:
                    k=open_links.pop()
                    if k>0: out.append('\x03' if rich else "[%d]"%k)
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
    return cur(title).strip(), '\n'.join(text).strip('\n'), links, forms, fields


def render(html,base,rich=False):
    t,x,l,_,_=_render(html,base,rich); return t,x,l
def render_full(html,base,rich=False): return _render(html,base,rich)

MAX_FIELDS=40
def clean_ctl(s): return "".join(" " if (ord(c)<32 or 127<=ord(c)<160) else c for c in s)
def strip_tags(s):
    o=[];in_tag=False
    for c in s:
        if c=='<': in_tag=True
        elif c=='>': in_tag=False
        elif not in_tag: o.append(c)
    return " ".join(decode_entities("".join(o)).split())
def add_field(out,fields,f,rich):
    idx=len(fields); fields.append(f)
    if f['kind']=='hidden': return
    append_collapsed(out," ")
    if rich: out.append('\x06%d\x07'%idx)
    elif f['kind']=='submit': out.append("[tombol: %s]"%f['label'])
    else: out.append("[kolom: %s]"%f['name'])
    append_collapsed(out," ")

# ===== port dari httpd.rs::clean_path (dengan validasi digit heksadesimal) =====
def clean_path(target):
    t=target.split('#')[0].split('?')[0]
    if not t.startswith('/'): return None
    b=t.encode(); out=bytearray(); i=0
    while i<len(b):
        if b[i]==ord('%'):
            hx=b[i+1:i+3]
            if len(hx)<2 or not all(c in b'0123456789abcdefABCDEF' for c in hx): return None
            out.append(int(hx,16)); i+=3
        else: out.append(b[i]); i+=1
    try: s=out.decode('utf-8')
    except UnicodeDecodeError: return None
    if '\0' in s or '\\' in s or any(seg=='..' for seg in s.split('/')): return None
    return s

def fs_path(path):   # port dari respond(): pemetaan URL -> jalur RAM disk
    return "/www/index.html" if path=="/" else "/www"+path.rstrip('/')


# ===== port dari apps.rs::layout (dengan widget formulir) =====
N,H='N','H'
def layout(text,cols,widths=(),labels=()):
    cols=max(cols,8); lines=[[]]; st={'w':0}; word=[]
    def push_char(line,c,s):
        if line and line[-1][1]==s: line[-1][0]+=c
        else: line.append([c,s])
    def put_word(space):
        if not word: return
        wl=len(word)
        if st['w']>0 and st['w']+(1 if space else 0)+wl>cols: lines.append([]); st['w']=0
        elif st['w']>0 and space:
            prev=lines[-1][-1][1] if lines[-1] else N
            push_char(lines[-1],' ',prev if word[0][1]==prev else N); st['w']+=1
        for c,s in word:
            if st['w']>=cols: lines.append([]); st['w']=0
            push_char(lines[-1],c,s); st['w']+=1
        word.clear()
    space=False; link=None; head=False; i=0
    while i<len(text):
        c=text[i]; i+=1
        if c=='\x01':
            n=0
            while i<len(text):
                d=text[i]; i+=1
                if d=='\x02': break
                if d.isdigit(): n=n*10+int(d)
            link=n
        elif c=='\x06':
            k=0
            while i<len(text):
                d=text[i]; i+=1
                if d=='\x07': break
                if d.isdigit(): k=k*10+int(d)
            had=bool(word); put_word(space)
            if had: space=False
            w=min(widths[k] if k<len(widths) else 0,cols)
            if w>0:
                label=labels[k] if k<len(labels) else ""
                if not label: txt=" "*w; s=('I',k)
                else: txt=" %s "%label; s=('B',k)
                for ch in txt[:w]: word.append((ch,s))
                put_word(space); space=False
        elif c=='\x03': link=None
        elif c=='\x04': head=True
        elif c=='\x05': head=False
        elif c=='\n': put_word(space); lines.append([]); st['w']=0; space=False
        elif c in ' \t': put_word(space); space=True
        else: word.append((c,('L',link) if link is not None else (H if head else N)))
    put_word(space)
    return lines
