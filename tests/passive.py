"""Simulasi handshake pasif (SYN_RCVD): dua ujung memakai salinan logika Rust yang sama,
satu aktif dan satu pasif, melewati jaringan yang menjatuhkan/menunda/mengacak paket."""
import random, tcpsim as T
M=T.M; FIN,SYN,RST,PSH,ACK=T.FIN,T.SYN,T.RST,T.PSH,T.ACK

class Peer(T.Client):
    """Logika klien yang sama + SynRcvd (port dari tcp_passive_open dan cabang SynRcvd di net.rs)."""
    def __init__(s,net,rng,dst): super().__init__(net,rng); s.dst=dst; s.accepted=False
    def xmit(s,now,seq,flags,data,syn=False):
        c=s.c; win=T.RCV_BUF_MAX-min(len(c.recv_buf),T.RCV_BUF_MAX)
        s.net.send(now,s.dst,dict(seq=seq&M,ack=c.rcv_nxt,flags=flags,win=win,data=bytes(data),mss=T.MSS if syn else None))
    def passive_open(s,now,g):
        c=s.c; c.state='SynRcvd'; c.rcv_nxt=(g['seq']+1)&M; c.snd_una=c.iss; c.snd_nxt=(c.iss+1)&M
        c.mss=min(T.MSS,max(g['mss'] or T.MSS,256)); c.deadline=now+100; c.retries=0
        s.xmit(now,c.iss,SYN|ACK,b'',True)
    def input(s,now,g):
        c=s.c
        if c.state=='SynRcvd' and not g['flags']&RST:
            if g['flags']&SYN and not g['flags']&ACK: s.xmit(now,c.iss,SYN|ACK,b'',True); return
            if g['flags']&ACK and g['ack']==(c.iss+1)&M:
                c.snd_una=g['ack']; c.snd_wnd=g['win']; c.cwnd=2*c.mss; c.state='Established'; c.deadline=0; c.retries=0; c.rto=100; s.accepted=True
            else: return
        super().input(now,g)
    def tick(s,now):
        c=s.c
        if c.state=='SynRcvd' and c.deadline and now>=c.deadline:
            c.retries+=1
            if c.retries>10: c.state='Closed'; c.error='timeout'; c.deadline=0; return
            c.rto=min(c.rto*2,800); c.cwnd=c.mss; c.deadline=now+c.rto; s.xmit(now,c.iss,SYN|ACK,b'',True); return
        super().tick(now)

def rst_reply(g):    # port dari tcp_rst
    if g['flags']&ACK: return dict(seq=g['ack']&M,ack=0,flags=RST,win=0,data=b'',mss=None)
    extra=len(g['data'])+(1 if g['flags']&(SYN|FIN) else 0)
    return dict(seq=0,ack=(g['seq']+extra)&M,flags=RST|ACK,win=0,data=b'',mss=None)

def run(seed,loss,size,listening=True,server_closes=True):
    rng=random.Random(seed); net=T.Net(loss,rng)
    resp=bytes(rng.getrandbits(8) for _ in range(size)); req=b"GET /x HTTP/1.1\r\n\r\n"
    A=Peer(net,rng,'B'); B=None; A.start(0)
    got=b''; req_sent=False; got_req=b''; resp_sent=False; a_closed=False
    for now in range(1,90000):
        for dst,g in net.deliver(now):
            if dst=='A': A.input(now,g)
            elif B is None:
                if g['flags']&SYN and not g['flags']&(ACK|RST):
                    if listening: B=Peer(net,rng,'A'); B.passive_open(now,g)
                    else: net.send(now,'A',rst_reply(g))
            else: B.input(now,g)
        A.tick(now)
        if B: B.tick(now)
        a=A.c
        if a.state=='Established' and not req_sent: A.write(now,req); req_sent=True
        got+=A.read(now)
        if a.fin_rcvd and not a.recv_buf and not a_closed: A.close(now); a_closed=True
        if B:
            b=B.c; got_req+=B.read(now)
            if got_req==req and not resp_sent and b.state in('Established','CloseWait'):
                B.write(now,resp); resp_sent=True
                if server_closes: B.close(now)
        if not listening:
            if a.state=='Closed': break
        elif a.state=='Closed' and (B is None or B.c.state in('Closed','TimeWait')): break
    return A,B,got,resp,req,got_req

if __name__=='__main__':
    fails=0; benign=0; runs=0
    for size in (0,300,1400,20000,90000):
        for loss in (0.0,0.05,0.15,0.25):
            for seed in range(8):
                runs+=1
                A,B,got,resp,req,got_req=run(seed*131+size,loss,size)
                data_ok = got==resp and got_req==req and B is not None and B.accepted
                if not data_ok:
                    fails+=1; print("GAGAL (data tidak lengkap) size=%d loss=%.2f seed=%d got=%d/%d A=%s B=%s errA=%s"%(size,loss,seed,len(got),len(resp),A.c.state,B.c.state if B else None,A.c.error))
                elif A.c.error is not None: benign+=1   # data utuh; galat hanya saat menutup
    print("pasif+aktif: %d skenario | data tidak lengkap: %d | galat jinak saat tutup (data utuh): %d"%(runs,fails,benign))
    bad=sum(not (lambda r:(r[0].c.state=='Closed' and r[0].c.error=='reset'))(run(sd,0.0,10,listening=False)) for sd in range(10))
    print("port tertutup -> RST: %d/10 benar"%(10-bad))
    bad2=sum(run(sd,0.3,10,listening=False)[0].c.state!='Closed' for sd in range(10))
    print("port tertutup + 30%% loss: %d/10 berakhir"%(10-bad2))
    import sys; sys.exit(1 if fails or bad or bad2 else 0)
