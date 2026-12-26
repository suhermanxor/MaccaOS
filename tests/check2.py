import random, tcpsim as T

# 1) apakah paket benar-benar hilang / diretransmisi?
ok,now,net,cli,srv,n=T.run(11,0.2,40000,False)
print("loss 20%%: ok=%s, paket terkirim=%d, hilang=%d (%.0f%%)" % (ok, net.sent, net.dropped, 100*net.dropped/net.sent))

# (tes nomor urut melingkar yang benar ada di check3.py)

# 3) uji mutasi: rusak logikanya, simulasi HARUS gagal
src=open('tcpsim.py').read()
def mutant(name, old, new, equivalent=False):
    assert old in src, name
    ns={}; exec(compile(src.replace(old,new,1),name,'exec'),ns)
    bad=0
    for seed in range(6):
        for loss in (0.1,0.2):
            ok,*_=ns['run'](seed,loss,30000,False)
            bad+= (not ok)
    if equivalent:
        print("mutasi %-34s -> gagal %d/12 skenario (mutan EKUIVALEN: min(n, len(send_buf)) membuat pengurangan 1 redundan; wajar lolos)" % (name, bad))
    else:
        print("mutasi %-34s -> gagal %d/12 skenario %s" % (name, bad, "(simulasi punya taring)" if bad else "(LOLOS: simulasi terlalu longgar!)"))
mutant("tanpa-cek-urutan-data",
       "if diff==0: fresh=data\n            elif diff>0 and diff<len(data): fresh=data[diff:]\n            else: fresh=b''",
       "fresh=data")
mutant("tanpa-retransmisi", "c.retries+=1\n        if c.retries>10", "return\n        if c.retries>10")
mutant("ack-fin-menggeser-data", "n=acked\n                if c.fin_sent and ack==c.snd_nxt: c.fin_acked=True; n-=1", "n=acked\n                if c.fin_sent and ack==c.snd_nxt: c.fin_acked=True", equivalent=True)
