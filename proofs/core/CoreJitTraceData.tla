-------------------------- MODULE CoreJitTraceData --------------------------
(* Fold JitLog.Order into the observed CoreJit actions. Number addresses on first use and slots across the whole recording.
   Retirements join their raise, and a pass or run end joins its collect. CoreJitTrace searches for the intervening model steps. *)
EXTENDS JitLog, TLC, Sequences, FiniteSets
CONSTANT StepLimit

Kinds == <<"RUN","END","END_IDLE","END_COLLECT","CHECK","PASS","DECODE","RETIRE","RAISE","WAIT",
           "ENGINE_NEW","ENGINE_FREE","CPU_NEW","CPU_FREE","FREE_PAGE","WORKER","TAKE","GIVE","RELEASE","DRAIN",
           "LOAD","ENTER","LOOK","FIND","CMP","LOADED","STORE_SLOT","BYTES","SWAP_SLOT","CALL","MISS","QUIET",
           "INSTALL_CMP","HOLD","FORGET","SWEEP_RAISE","DROP_MODULES","QEND","RESTORE","RESTORE_END","FORGET_SLOTS",
           "SLOTS","INSTALL_SAME","CALL_BEGIN","COLLECT","GROUP_SLOT","GROUP_BYTES">>
Row(i) == Records[Order[i]]
Kind(r) == Kinds[r[1]]
Values(f) == {f[x] : x \in DOMAIN f}
AtLeastOne(n) == IF n < 1 THEN 1 ELSE n
Larger(a,b) == IF a > b THEN a ELSE b
Get(f,x,other) == IF x \in DOMAIN f THEN f[x] ELSE other
Put(f,x,y) == (x :> y) @@ f
Number(f,x) == Get(f,x,Cardinality(DOMAIN f)+1)
Numbered(f,x) == IF x \in DOMAIN f THEN f ELSE Put(f,x,Number(f,x))

\* Rank every observed slot, even those named beyond the checked prefix.
SlotsIn(r) == CASE Kind(r) = "TAKE" /\ r[5] # 0 -> r[5]..(r[5]+r[3]-1)
                [] Kind(r) \in {"GIVE","RELEASE","LOAD"} -> r[3]..(r[3]+r[4]-1)
                [] Kind(r) \in {"ENTER","STORE_SLOT","FIND"} -> {r[5]}
                [] Kind(r) \in {"SWAP_SLOT","GROUP_SLOT"} -> {r[5],r[6]}
                [] Kind(r) = "LOADED" -> {r[4],r[5]}
                [] Kind(r) = "CALL" -> {r[3]}
                [] OTHER -> {}
Named == (UNION {SlotsIn(r) : r \in Values(Records)}) \ {0,-1}
UnsignedLess(a,b) == IF (a < 0) = (b < 0) THEN a < b ELSE b < 0
Ranks == [x \in Named |-> 1 + Cardinality({y \in Named : UnsignedLess(y,x)})]
Slot(x) == IF x \in {-1,0} THEN x ELSE Get(Ranks,x,0)

\* Look past the prefix in the same thread. Search in a balanced tree so a long
\* gap between observations on two workers does not consume the JVM stack.
RECURSIVE FindNext(_,_,_,_)
FindNext(t,kinds,lo,hi) ==
    IF lo > hi THEN 0 ELSE IF lo = hi THEN
        IF Row(lo)[2] = t /\ Kind(Row(lo)) \in kinds THEN lo ELSE 0
    ELSE LET m == (lo+hi) \div 2
             RightIfAbsent(j) == IF j # 0 THEN j ELSE FindNext(t,kinds,m+1,hi)
         IN RightIfAbsent(FindNext(t,kinds,lo,m))
NextOf(i,t,kinds) == FindNext(t,kinds,i+1,Len(Order))
Auxiliary == {"RELEASE","GIVE","WORKER","FREE_PAGE","RETIRE","COLLECT"}

Initial == [threads |-> <<>>, engines |-> <<>>, cpus |-> <<>>, guest |-> <<>>, seen |-> {},
            charges |-> <<>>, group |-> <<>>, live |-> <<>>, pageG |-> <<>>, peak |-> 1, running |-> {}, runners |-> {},
            retired |-> <<>>, collect |-> <<>>, here |-> <<>>, callK |-> <<>>, freeing |-> {},
            restoring |-> {}, maxW |-> 0, refused |-> FALSE, stores |-> 0,
            calls |-> 0, names |-> {}, news |-> 0, restores |-> 0, misses |-> 0, count |-> 0, cut |-> ""]
EmptyStep == [raw |-> 0, k |-> "", t |-> 0, e |-> 0, c |-> 0, d |-> 0, g |-> 0, w |-> 0, s |-> 0, n |-> 0, v |-> 0, b |-> 0]
Pair(s,out) == [s |-> s, out |-> out]
Skip(s) == Pair(s,<<>>)
Emit(s,x) == Pair([s EXCEPT !.count = @+1],<<x>>)
CallNames == <<"enable","disable","install","clear">>

Advance(prev,i) ==
    LET r == Row(i)
        k == Kind(r)
        t == r[2]
        a == r[3]
        b == r[4]
        c == r[5]
        s == [prev EXCEPT !.threads = Numbered(@,t),
                   !.freeing = IF k \in {"RELEASE","GIVE","WORKER","FREE_PAGE","DROP_MODULES","COLLECT"} THEN @ ELSE @ \ {t}]
        cleared == [s EXCEPT !.charges=Put(@,a,<<>>)]
        charged == [s EXCEPT !.charges=Put(@,a,Put(Get(@,a,<<>>),b,c))]
        e == Number(s.engines,a)
        cpu == Number(s.cpus,b)
        g == Number(s.guest,c)
        withE == [s EXCEPT !.engines = Numbered(@,a)]
        withC == [s EXCEPT !.cpus = Numbered(@,b)]
        withEC == [withE EXCEPT !.cpus = Numbered(@,b)]
        step(name) == [EmptyStep EXCEPT !.raw = i, !.k = name, !.t = s.threads[t]]
        page(p) == Get(s.live,p,0)
        free == [s EXCEPT !.live = Put(@,a,0)]
        liveNumbers == Values(s.live)
        fresh == CHOOSE x \in 1..(Cardinality(liveNumbers)+1) : x \notin liveNumbers /\ 1..(x-1) \subseteq liveNumbers
        retired == Get(s.retired,t,<<>>)
        following(ks) == NextOf(i,t,ks)
        stop(why) == Skip([s EXCEPT !.cut = why])
    IN CASE
          k = "FREE_PAGE" -> Emit(free,[step("free") EXCEPT !.d=page(a)])
       [] t \in s.restoring ->
          CASE k = "RESTORE_END" -> Emit([withE EXCEPT !.restoring = @ \ {t}], [step("rend") EXCEPT !.e=e])
            [] k = "HOLD" -> Emit(withC,[step("rhold") EXCEPT !.c=cpu, !.b=c])
            [] k = "FORGET" -> Emit(cleared,[step("rforget") EXCEPT !.d=page(a)])
            [] k = "FORGET_SLOTS" -> Emit(s,step("rslots"))
            [] k \in {"SWEEP_RAISE","DROP_MODULES","COLLECT"} -> Emit(withE,[step(k) EXCEPT !.e=e])
            [] OTHER -> Emit(s,step("unexpected"))
       [] k = "RUN" -> Emit([withEC EXCEPT !.running = @ \cup {t}, !.runners = @ \cup {s.threads[t]}],
                             [step("run") EXCEPT !.e=e, !.c=cpu])
       [] k = "END" -> Emit([withE EXCEPT !.running = @ \ {t}], [step("end") EXCEPT !.e=e])
       [] k = "END_IDLE" -> Emit(s,step("runend"))
       [] k \in {"PASS","END_COLLECT"} -> Skip([s EXCEPT !.collect = Put(@,t,IF k="PASS" THEN "pass" ELSE "runend")])
       [] k = "COLLECT" -> LET name == Get(s.collect,t,"")
                           IN IF name="" THEN Skip(s) ELSE Emit([s EXCEPT !.collect = Put(@,t,"")],step(name))
       [] k = "CHECK" -> Emit(withC,[step("check") EXCEPT !.c=cpu])
       [] k = "DECODE" -> Emit([withE EXCEPT !.live=Put(@,b,fresh), !.charges=Put(@,b,<<>>), !.pageG=Put(@,b,g), !.guest=Numbered(@,c),
                                             !.peak=Larger(@,fresh)], [step("decode") EXCEPT !.e=e, !.d=fresh, !.g=g])
       [] k = "RETIRE" -> Skip([s EXCEPT !.retired=Put(@,t,Append(retired,b))])
       [] k = "RAISE" ->
          LET j == following(Values(Kinds) \ Auxiliary)
              u == [withE EXCEPT !.retired=Put(@,t,<<>>), !.stores=@+1]
          IN IF Len(retired)>1 THEN Skip([withE EXCEPT !.cut="multiple pages in one raise"])
             ELSE IF j=0 THEN Skip([withE EXCEPT !.cut="missing raise lookahead"])
             ELSE IF retired = <<>> /\ t \in s.running THEN Skip([u EXCEPT !.cut="guest raise without retire"])
             ELSE LET name == IF retired = <<>> THEN "hraise" ELSE IF t \in s.running THEN "store" ELSE "hretire"
                  IN Emit(u,[step(name) EXCEPT !.e=e, !.b=IF Kind(Row(j))="WAIT" THEN 1 ELSE 0,
                                               !.g=IF retired = <<>> THEN 0 ELSE Get(s.pageG,Head(retired),0)])
       [] k = "WAIT" -> Emit(s,step("wait"))
       [] k = "ENGINE_NEW" -> IF a \in s.seen THEN Emit([withE EXCEPT !.news=@+1],[step("enew") EXCEPT !.e=e])
                              ELSE Skip([withE EXCEPT !.seen=@ \cup {a}])
       [] k = "ENGINE_FREE" -> Emit([withE EXCEPT !.freeing=@ \cup {t}],[step("efree") EXCEPT !.e=e])
       [] k \in {"CPU_NEW","CPU_FREE"} -> Emit(withEC,[step(IF k="CPU_NEW" THEN "cnew" ELSE "cfree") EXCEPT !.e=e, !.c=cpu])
       [] k = "WORKER" ->
          IF a # 1 THEN Skip([s EXCEPT !.here=Put(@,t,b)])
          ELSE LET j == IF b = -1 THEN 0 ELSE following({"ENTER"})
                   u == [s EXCEPT !.maxW=Larger(@,b)]
               IN IF j=0 /\ b # -1 THEN Skip([u EXCEPT !.cut="missing worker entry"])
                  ELSE Emit(u,[step("worker") EXCEPT !.w=b, !.d=IF j=0 THEN 0 ELSE page(Row(j)[3])])
       [] k = "TAKE" -> Emit([s EXCEPT !.maxW=Larger(@,b)],[step("take") EXCEPT !.s=Slot(c), !.n=a, !.w=b])
       [] k = "GIVE" -> Emit(s,[step("give") EXCEPT !.s=Slot(a), !.n=b])
       [] k = "RELEASE" -> Emit(s,[step("release") EXCEPT !.s=Slot(a), !.n=b, !.v=c, !.w=Get(s.here,t,-1)])
       [] k = "DRAIN" -> Emit(s,[step("drain") EXCEPT !.w=a, !.n=b])
       [] k = "LOAD" -> Emit([s EXCEPT !.refused=@ \/ c=0],[step("load") EXCEPT !.s=Slot(a), !.n=b, !.b=c])
       [] k = "ENTER" -> Emit(s,[step("enter") EXCEPT !.d=page(a), !.w=b, !.s=Slot(c)])
       [] k = "LOOK" -> Emit(s,[step("look") EXCEPT !.d=page(a), !.w=b, !.b=c])
       [] k = "FIND" -> Emit(withE,[step("find") EXCEPT !.e=e, !.b=b, !.s=Slot(c)])
       [] k = "CMP" -> Emit(s,[step("cmp") EXCEPT !.b=IF a=0 THEN 1 ELSE 0])
       [] k = "LOADED" -> Emit(withE,[step("loaded") EXCEPT !.e=e, !.s=Slot(b), !.v=Slot(c)])
       [] k = "STORE_SLOT" -> Emit(s,[step("sstore") EXCEPT !.d=page(a), !.w=b, !.s=Slot(c)])
       [] k = "BYTES" ->
          LET expected == Get(s.group,t,0)
          IN IF expected # 0 /\ expected # c THEN Emit(s,step("wrong_account"))
             ELSE Emit([charged EXCEPT !.group=Put(@,t,0)],[step("bytes") EXCEPT !.d=page(a), !.w=b])
       [] k = "GROUP_SLOT" -> Emit(s,[step("gslot") EXCEPT !.d=page(a), !.w=b, !.s=Slot(c), !.v=Slot(r[6])])
       \* The old charge belongs to this cell. The trigger must publish
       \* the very same group account after releasing the neighbour's slot.
       [] k = "GROUP_BYTES" ->
          IF r[6] # Get(Get(s.charges,a,<<>>),b,0) THEN Emit(s,step("gbytes"))
          ELSE Emit([charged EXCEPT !.group=Put(@,t,c)],[step("gbytes") EXCEPT !.d=page(a), !.w=b, !.b=c, !.v=r[6]])
       [] k = "SWAP_SLOT" -> Emit(s,[step("swap") EXCEPT !.d=page(a), !.w=b, !.s=Slot(c)])
       [] k = "CALL" -> Emit(s,[step("call") EXCEPT !.s=Slot(a)])
       [] k = "MISS" -> Emit([s EXCEPT !.misses=@+1],[step("miss") EXCEPT !.d=page(a), !.b=b])
       [] k = "CALL_BEGIN" -> Skip([s EXCEPT !.callK=Put(@,t,b)])
       [] k = "QUIET" -> LET v == Get(s.callK,t,0)
                         IN Emit([withE EXCEPT !.calls=IF v=3 THEN @ ELSE @+1, !.names=IF v=0 THEN @ ELSE @ \cup {Get(CallNames,v,"undefined")}],
                                 [step("quiet") EXCEPT !.e=e, !.v=v, !.b=b])
       [] k = "INSTALL_CMP" ->
          Emit([withE EXCEPT !.calls=@+1, !.names=@ \cup {"install"}],
               [step("icmp") EXCEPT !.e=e, !.b=b, !.w=c, !.v=r[6]])
       [] k = "INSTALL_SAME" -> Skip(s)
       [] k = "HOLD" -> Emit(withC,[step("hold") EXCEPT !.c=cpu, !.b=c])
       [] k = "FORGET" -> Emit(cleared,[step("forget") EXCEPT !.d=page(a)])
       [] k = "SWEEP_RAISE" -> Emit(s,step("sraise"))
       [] k = "DROP_MODULES" -> IF t \in s.freeing THEN Skip(s) ELSE Emit(s,step("drop"))
       [] k = "QEND" -> Emit(s,step("qend"))
       [] k = "RESTORE" -> Emit([withE EXCEPT !.restoring=@ \cup {t}, !.restores=@+1],[step("restore") EXCEPT !.e=e])
       [] k = "FORGET_SLOTS" -> Emit([s EXCEPT !.restores=@+1],step("reset"))
       [] k = "RESTORE_END" -> Emit(s,step("unexpected"))
       [] k = "SLOTS" -> IF s.count>0 /\ b # 0 /\ Cardinality(Named)>b THEN stop("slot range too small")
                         ELSE Skip(s)

RECURSIVE Fold(_,_,_)
Fold(s,lo,hi) ==
    IF lo>hi \/ s.count>=StepLimit \/ s.cut#"" THEN Skip(s)
    ELSE IF lo=hi THEN Advance(s,lo)
    ELSE LET m == (lo+hi) \div 2
             Join(left) == LET right == Fold(left.s,m+1,hi) IN Pair(right.s,left.out \o right.out)
         IN Join(Fold(s,lo,m))
Prepared == Fold(Initial,1,Len(Order))
=============================================================================
