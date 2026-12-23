import random, tcpsim as T

class Rng(random.Random):
    """getrandbits(32) pertama (klien) dan kedua (server) dipaksa dekat 2^32."""
    def __init__(s,seed,forced): super().__init__(seed); s.forced=list(forced)
    def getrandbits(s,k):
        if k==32 and s.forced: return s.forced.pop(0)
        return super().getrandbits(k)

def scenario(seed,loss,size,iss_c,iss_s,mode):
    rng=Rng(seed,[iss_c,iss_s]); net=T.Net(loss,rng)
    resp=bytes(random.Random(seed).getrandbits(8) for _ in range(size)); req=b"GET / HTTP/1.1\r\n\r\n"
    cli=T.Client(net,rng); srv=T.Server(net,resp,rng); cli.start(0)
    assert cli.c.iss==iss_c and srv.iss==iss_s, "ISS tidak terpaksa"
    got=b''; sent=False; closed=False
    for now in range(1,80000):
        for dst,g in net.deliver(now): (cli if dst=='cli' else srv).input(now,g)
        cli.tick(now); srv.tick(now); c=cli.c
        if c.state=='Established' and not sent:
            cli.write(now,req); sent=True
            if mode=='halfclose': cli.close(now); closed=True      # FIN langsung setelah permintaan
        got+=cli.read(now)
        if mode!='halfclose' and c.fin_rcvd and not c.recv_buf and not closed: cli.close(now); closed=True
        if c.state=='Closed' or c.error: break
    return got==resp and cli.c.error is None

tests=0; fails=0
for iss_c,iss_s in ((0xFFFFFF00,0xFFFFFE00),(0xFFFFFFFF,0x00000001),(0x7FFFFFF0,0x7FFFFF00),(0,0)):
    for mode in ('normal','halfclose'):
        for loss in (0.0,0.05,0.2):
            for size in (0,700,30000):
                for seed in range(4):
                    tests+=1
                    if not scenario(seed,loss,size,iss_c,iss_s,mode):
                        fails+=1; print("GAGAL iss=%#x/%#x mode=%s loss=%.2f size=%d seed=%d"%(iss_c,iss_s,mode,loss,size,seed))
print("wrap-around + half-close: %d skenario, gagal %d"%(tests,fails))
