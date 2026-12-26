import random, sys
M=0xFFFFFFFF
def s32(x):                      # (x as i32) dari selisih u32
    x&=M; return x-(1<<32) if x&0x80000000 else x
FIN,SYN,RST,PSH,ACK=1,2,4,8,0x10
MSS=1400; RCV_BUF_MAX=16384

class Net:
    def __init__(s,loss,rng): s.q=[]; s.loss=loss; s.rng=rng; s.sent=0; s.dropped=0
    def send(s,now,dst,seg):
        s.sent+=1
        if s.rng.random()<s.loss: s.dropped+=1; return
        s.q.append((now+s.rng.randint(1,4),s.rng.random(),dst,seg))   # jeda acak => urutan bisa tertukar
    def deliver(s,now):
        due=[x for x in s.q if x[0]<=now]; s.q=[x for x in s.q if x[0]>now]
        due.sort(key=lambda x:(x[0],x[1])); return [(d,g) for _,_,d,g in due]

# ================= klien: port dari net.rs =================
class Conn: pass
class Client:
    def __init__(s,net,rng):
        s.net=net; c=Conn(); s.c=c
        c.iss=rng.getrandbits(32); c.state='SynSent'
        c.snd_una=c.iss; c.snd_nxt=(c.iss+1)&M; c.snd_wnd=0; c.rcv_nxt=0
        c.send_buf=bytearray(); c.recv_buf=bytearray(); c.mss=MSS; c.cwnd=2*MSS
        c.fin_wanted=c.fin_sent=c.fin_acked=c.fin_rcvd=False
        c.rto=100; c.deadline=0; c.retries=0; c.tw=0; c.error=None
    def start(s,now):
        s.c.deadline=now+100; s.xmit(now,s.c.iss,SYN,b'',True)
    def xmit(s,now,seq,flags,data,syn=False):
        c=s.c; win=RCV_BUF_MAX-min(len(c.recv_buf),RCV_BUF_MAX)
        s.net.send(now,'srv',dict(seq=seq&M,ack=c.rcv_nxt,flags=flags,win=win,data=bytes(data),mss=MSS if syn else None))
    def ack_now(s,now): s.xmit(now,s.c.snd_nxt,ACK,b'')
    def advance(s,now):
        c=s.c
        if c.state=='Established':
            if c.fin_rcvd: c.state='CloseWait'
        elif c.state=='FinWait1':
            if c.fin_acked and c.fin_rcvd: c.state='TimeWait'; c.tw=now+200
            elif c.fin_acked: c.state='FinWait2'
            elif c.fin_rcvd: c.state='Closing'
        elif c.state=='FinWait2':
            if c.fin_rcvd: c.state='TimeWait'; c.tw=now+200
        elif c.state=='Closing':
            if c.fin_acked: c.state='TimeWait'; c.tw=now+200
        elif c.state=='LastAck':
            if c.fin_acked: c.state='Closed'
    def output(s,now):
        c=s.c
        while True:
            if c.state not in('Established','CloseWait') or c.fin_sent: break
            inflight=(c.snd_nxt-c.snd_una)&M
            unsent=max(len(c.send_buf)-inflight,0)
            room=max(min(c.snd_wnd,c.cwnd)-inflight,0)
            chunk=min(c.mss,unsent,room)
            if chunk==0: break
            data=bytes(c.send_buf[inflight:inflight+chunk]); nxt=c.snd_nxt
            s.xmit(now,nxt,ACK|PSH,data); c.snd_nxt=(c.snd_nxt+chunk)&M
            if c.deadline==0: c.deadline=now+c.rto
        if c.fin_wanted and not c.fin_sent and c.state in('Established','CloseWait'):
            inflight=(c.snd_nxt-c.snd_una)&M
            if max(len(c.send_buf)-inflight,0)==0:
                nxt=c.snd_nxt; s.xmit(now,nxt,FIN|ACK,b'')
                c.fin_sent=True; c.snd_nxt=(nxt+1)&M
                c.state='FinWait1' if c.state=='Established' else 'LastAck'
                if c.deadline==0: c.deadline=now+c.rto
    def input(s,now,g):
        c=s.c; seq,ack,flags,win,data=g['seq'],g['ack'],g['flags'],g['win'],g['data']
        if flags&RST:
            if c.state!='Closed': c.state='Closed'; c.error='reset'
            return
        if c.state=='SynSent':
            if flags&(SYN|ACK)==(SYN|ACK) and ack==(c.iss+1)&M:
                c.rcv_nxt=(seq+1)&M; c.snd_una=ack; c.snd_nxt=ack; c.snd_wnd=win
                if g['mss']: c.mss=min(c.mss,max(g['mss'],256))
                c.cwnd=2*c.mss; c.state='Established'; c.deadline=0; c.retries=0; c.rto=100
                s.ack_now(now)
            return
        if c.state=='Closed': return
        if c.state=='TimeWait':
            if flags&FIN: s.ack_now(now)
            return
        if flags&ACK:
            acked=s32(ack-c.snd_una); out=s32(c.snd_nxt-c.snd_una)
            if 0<acked<=out:
                n=acked
                if c.fin_sent and ack==c.snd_nxt: c.fin_acked=True; n-=1
                n=min(n,len(c.send_buf)); del c.send_buf[:n]
                c.snd_una=ack; c.retries=0; c.rto=100; c.cwnd=min(c.cwnd+c.mss,8*c.mss)
                c.deadline=0 if c.snd_una==c.snd_nxt else now+c.rto
            c.snd_wnd=win
        need_ack=False
        if data:
            diff=s32(c.rcv_nxt-seq)
            if diff==0: fresh=data
            elif diff>0 and diff<len(data): fresh=data[diff:]
            else: fresh=b''
            if fresh:
                room=RCV_BUF_MAX-len(c.recv_buf); take=min(len(fresh),room)
                c.recv_buf+=fresh[:take]; c.rcv_nxt=(c.rcv_nxt+take)&M
            need_ack=True
        if flags&FIN:
            fin_seq=(seq+len(data))&M
            if fin_seq==c.rcv_nxt and not c.fin_rcvd: c.rcv_nxt=(c.rcv_nxt+1)&M; c.fin_rcvd=True
            need_ack=True
        s.advance(now)
        if need_ack: s.ack_now(now)
        s.output(now)
    def tick(s,now):
        c=s.c
        if c.state=='TimeWait' and now>=c.tw: c.state='Closed'; return
        if c.state in('Closed','TimeWait') or c.deadline==0 or now<c.deadline: return
        c.retries+=1
        if c.retries>10: c.state='Closed'; c.error='timeout'; c.deadline=0; return
        c.rto=min(c.rto*2,800); c.cwnd=c.mss; c.deadline=now+c.rto
        if c.state=='SynSent': s.xmit(now,c.iss,SYN,b'',True); return
        inflight=(c.snd_nxt-c.snd_una)&M; di=inflight-(1 if c.fin_sent else 0)
        if di>0:
            n=min(c.mss,di,len(c.send_buf)); s.xmit(now,c.snd_una,ACK|PSH,bytes(c.send_buf[:n]))
        elif c.fin_sent and not c.fin_acked: s.xmit(now,(c.snd_nxt-1)&M,FIN|ACK,b'')
    # API aplikasi
    def write(s,now,d): s.c.send_buf+=d; s.output(now)
    def read(s,now):
        c=s.c; d=bytes(c.recv_buf)
        if d: c.recv_buf.clear(); s.ack_now(now)
        return d
    def close(s,now): s.c.fin_wanted=True; s.output(now)

# ================= server independen (go-back-N sederhana) =================
class Server:
    def __init__(s,net,resp,rng):
        s.net=net; s.resp=resp; s.iss=rng.getrandbits(32); s.state='LISTEN'
        s.rcv_nxt=0; s.base=0; s.nxt=0; s.cwnd=6*MSS; s.cwin=65535; s.rto=30; s.dl=0
        s.fin_sent=False; s.fin_acked=False; s.cfin=False; s.req=b''; s.mss=MSS
    def tx(s,now,seq,flags,data=b'',syn=False):
        s.net.send(now,'cli',dict(seq=seq&M,ack=s.rcv_nxt,flags=flags,win=65535,data=data,mss=MSS if syn else None))
    def input(s,now,g):
        seq,ack,flags,data=g['seq'],g['ack'],g['flags'],g['data']
        if s.state=='LISTEN':
            if flags&SYN:
                s.rcv_nxt=(seq+1)&M; s.state='SYNRCVD'; s.tx(now,s.iss,SYN|ACK,syn=True); s.dl=now+s.rto
            return
        if s.state=='SYNRCVD':
            if flags&SYN: s.tx(now,s.iss,SYN|ACK,syn=True); return     # SYN ulang
            if flags&ACK and ack==(s.iss+1)&M: s.state='EST'; s.dl=0
            else: return
        s.cwin=g['win']
        if flags&ACK:
            off=s32(ack-(s.iss+1))           # byte data (+1 untuk FIN) yang di-ACK
            if s.fin_sent and off==len(s.resp)+1: s.fin_acked=True; off-=1
            if 0<off<=len(s.resp) and off>s.base: s.base=off; s.dl=now+s.rto if s.base<s.nxt or s.fin_sent else 0
            if s.base>s.nxt: s.nxt=s.base
        need=False
        if data:
            d=s32(s.rcv_nxt-seq)
            if d==0: s.req+=data; s.rcv_nxt=(s.rcv_nxt+len(data))&M
            elif 0<d<len(data): s.req+=data[d:]; s.rcv_nxt=(s.rcv_nxt+len(data)-d)&M
            need=True
        if flags&FIN:
            if (seq+len(data))&M==s.rcv_nxt and not s.cfin: s.rcv_nxt=(s.rcv_nxt+1)&M; s.cfin=True
            need=True
        if need: s.tx(now,(s.iss+1+s.nxt+(1 if s.fin_sent else 0))&M,ACK)
        s.pump(now)
    def pump(s,now):
        if s.state!='EST' or not s.req: return
        while s.nxt<len(s.resp):
            inflight=s.nxt-s.base
            room=min(s.cwnd,s.cwin)-inflight
            n=min(MSS,len(s.resp)-s.nxt,room)
            if n<=0: break
            s.tx(now,s.iss+1+s.nxt,ACK|PSH,s.resp[s.nxt:s.nxt+n]); s.nxt+=n
            if s.dl==0: s.dl=now+s.rto
        if s.nxt==len(s.resp) and s.base==len(s.resp) and not s.fin_sent:
            s.tx(now,s.iss+1+len(s.resp),FIN|ACK); s.fin_sent=True; s.dl=now+s.rto
    def tick(s,now):
        if s.dl==0 or now<s.dl: return
        s.dl=now+s.rto
        if s.state=='SYNRCVD': s.tx(now,s.iss,SYN|ACK,syn=True); return
        if s.fin_sent and s.base==len(s.resp) and not s.fin_acked: s.tx(now,s.iss+1+len(s.resp),FIN|ACK); return
        if s.base<len(s.resp):
            s.nxt=s.base; n=min(MSS,len(s.resp)-s.base); s.tx(now,s.iss+1+s.base,ACK|PSH,s.resp[s.base:s.base+n]); s.nxt=s.base+n

def run(seed,loss,size,client_closes_first=False,verbose=False):
    rng=random.Random(seed); net=Net(loss,rng)
    resp=bytes(rng.getrandbits(8) for _ in range(size)); req=b"GET / HTTP/1.1\r\n\r\n"*3
    cli=Client(net,rng); srv=Server(net,resp,rng)
    cli.start(0); got=b''; sent_req=False; closed_by_app=False
    for now in range(1,60000):
        for dst,g in net.deliver(now):
            (cli if dst=='cli' else srv).input(now,g)
        cli.tick(now); srv.tick(now)
        c=cli.c
        if c.state=='Established' and not sent_req: cli.write(now,req); sent_req=True
        d=cli.read(now)
        if d: got+=d
        if client_closes_first and sent_req and len(got)>=len(resp) and not closed_by_app: cli.close(now); closed_by_app=True
        if c.fin_rcvd and not c.recv_buf and not closed_by_app and not client_closes_first: cli.close(now); closed_by_app=True
        if c.state=='Closed': break
        if c.error: break
    ok = got==resp and cli.c.error is None and srv.req==req
    return ok, now, net, cli, srv, len(got)

if __name__=="__main__":
    fails=0; runs=0; worst=0
    for size in (0,1,500,1400,1401,5000,40000,150000):
        for loss in (0.0,0.02,0.1,0.2):
            for seed in range(6):
                for first in (False,True):
                    ok,now,net,cli,srv,n=run(seed*7919+size,loss,size,first)
                    runs+=1; worst=max(worst,now)
                    if not ok:
                        fails+=1
                        print("GAGAL size=%d loss=%.2f seed=%d client_closes_first=%s got=%d state=%s err=%s srv_fin_acked=%s t=%d"%(size,loss,seed,first,n,cli.c.state,cli.c.error,srv.fin_acked,now))
    print("jalan: %d, gagal: %d, tick terlama: %d (=%.1f s simulasi)"%(runs,fails,worst,worst/100))
    sys.exit(1 if fails else 0)
