import sys,glob
def balance(src):
    """Hitung kurung di luar string/karakter/komentar, dengan pelacakan baris untuk diagnosis."""
    st=[]; i=0; n=len(src); line=1; pairs={')':'(',']':'[','}':'{'}
    while i<n:
        c=src[i]
        if c=='\n': line+=1; i+=1; continue
        if src.startswith('//',i):
            while i<n and src[i]!='\n': i+=1
            continue
        if src.startswith('/*',i):
            d=1; i+=2
            while i<n and d:
                if src.startswith('/*',i): d+=1; i+=2
                elif src.startswith('*/',i): d-=1; i+=2
                else:
                    if src[i]=='\n': line+=1
                    i+=1
            continue
        if c=='r' and (src.startswith('r"',i) or src.startswith('r#',i)) and (i==0 or not (src[i-1].isalnum() or src[i-1]=='_')):
            j=i+1; h=0
            while j<n and src[j]=='#': h+=1; j+=1
            if j<n and src[j]=='"':
                end='"'+'#'*h; k=src.find(end,j+1)
                if k<0: return "string mentah tidak tertutup di baris %d"%line
                line+=src.count('\n',i,k); i=k+len(end); continue
        if c=='"':
            i+=1
            while i<n and src[i]!='"':
                if src[i]=='\\': i+=1
                if i<n and src[i]=='\n': line+=1
                i+=1
            i+=1; continue
        if c=="'":
            # karakter ('x', '\n', '\u{..}') atau lifetime ('a)
            if i+1<n and src[i+1]=='\\':
                k=src.find("'",i+3 if src[i+2]!="'" else i+3)
                if src[i+2]=='u' and src[i+3]=='{':
                    k=src.find("'",src.find('}',i)+0); i=k+1; continue
                i=src.find("'",i+3)+1; continue
            if i+2<n and src[i+2]=="'": i+=3; continue
            i+=1; continue
        if c in '([{': st.append((c,line))
        elif c in ')]}':
            if not st or st[-1][0]!=pairs[c]: return "kurung '%s' tidak cocok di baris %d (tumpukan: %s)"%(c,line,st[-1] if st else None)
            st.pop()
        i+=1
    return None if not st else "kurung '%s' dari baris %d tidak tertutup"%st[-1]

bad=0
for f in sorted(glob.glob('kernel/src/*.rs')):
    r=balance(open(f).read())
    if r: bad+=1; print("MASALAH", f, "->", r)
print("pemeriksa leksikal: %d file diperiksa, %d bermasalah"%(len(glob.glob('kernel/src/*.rs')),bad))
