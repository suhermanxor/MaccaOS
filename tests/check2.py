import random, tcpsim as T

# 1) apakah paket benar-benar hilang / diretransmisi?
ok,now,net,cli,srv,n=T.run(11,0.2,40000,False)
print("loss 20%%: ok=%s, paket terkirim=%d, hilang=%d (%.0f%%)" % (ok, net.sent, net.dropped, 100*net.dropped/net.sent))

# 2) nomor urut melingkar: paksa ISS klien dan server dekat 2^32
class Rng(random.Random):
    def __init__(s,seed): super().__init__(seed); s.n=0
    def getrandbits(s,k):
        s.n+=1
        return 0xFFFFFF00 if (k==32 and s.n<=2) else super().getrandbits(k)
def run_wrap(seed,loss,size):
    rng=Rng(seed); net=T.Net(loss,rng)
    resp=bytes(rng.randrange(256) for _ in range(size)); req=b"GET / HTTP/1.1\r\n\r\n"
    cli=T.Client(net,rng); srv=T.Server(net,resp,rng); cli.start(0); got=b''; sent=False; closed=False
    print("   ISS klien=%#x server=%#x" % (cli.c.iss, srv.iss)) if seed==0 else None
    for now in range(1,60000):
        for dst,g in net.deliver(now): (cli if dst=='cli' else srv).input(now,g)
        cli.tick(now); srv.tick(now); c=cli.c
        if c.state=='Established' and not sent: cli.write(now,req); sent=True
        got+=cli.read(now)
        if c.fin_rcvd and not c.recv_buf and not closed: cli.close(now); closed=True
        if c.state=='Closed' or c.error: break
    return got==resp and cli.c.error is None
res=[run_wrap(s,l,sz) for s in range(5) for l in (0.0,0.1) for sz in (500,30000)]
print("nomor urut melingkar (ISS=0xFFFFFF00): %d/%d lulus" % (sum(res),len(res)))

# 3) uji mutasi: rusak logikanya, simulasi HARUS gagal
src=open('tcpsim.py').read()
def mutant(name, old, new):
    assert old in src, name
    ns={}; exec(compile(src.replace(old,new,1),name,'exec'),ns)
    bad=0
    for seed in range(6):
        for loss in (0.1,0.2):
            ok,*_=ns['run'](seed,loss,30000,False)
            bad+= (not ok)
    print("mutasi %-34s -> gagal %d/12 skenario %s" % (name, bad, "(simulasi punya taring)" if bad else "(LOLOS: simulasi terlalu longgar!)"))
mutant("tanpa-cek-urutan-data",
       "if diff==0: fresh=data\n            elif diff>0 and diff<len(data): fresh=data[diff:]\n            else: fresh=b''",
       "fresh=data")
mutant("tanpa-retransmisi", "c.retries+=1\n        if c.retries>6", "return\n        if c.retries>6")
mutant("ack-fin-menggeser-data", "n=acked\n                if c.fin_sent and ack==c.snd_nxt: c.fin_acked=True; n-=1", "n=acked\n                if c.fin_sent and ack==c.snd_nxt: c.fin_acked=True")
