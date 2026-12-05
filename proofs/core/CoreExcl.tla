------------------------------ MODULE CoreExcl ------------------------------
(* The lock of the doubleword pairs (crates/core/src/mem_ops.rs: exclp, PAIR_LOCK; classes/lse.rs: casp; the host atomics are those of
   Atom in vmem.rs, and the monitor is in Ctx, state.rs), with several cpus of one engine in their own host threads.

   WHAT THIS IS. A model of one critical section, written by reading the code. It is not a proof of the code: nothing checks that the code
   does what the model does. A change to exclp or to casp changes the steps here, in the same pull request.

   Memory is three doublewords: s, a word on its own, and lo, hi, which form a 16-byte pair. A single access (ldxr/stxr, str, stlr, cas,
   swp, ldadd and the like) is one host atomic operation, so it is one step. A pair access (ldxp/stxp of doublewords, casp of doublewords)
   takes PAIR_LOCK and then loads or stores the halves one at a time: every such host access is a step.

   The monitor is (address, value seen), and a store-exclusive is a compare-and-swap against it (cpu.h says so, and says where that differs
   from the architecture: a store of the same value, and a value that returns). The model checks, for accesses to the halves as pairs only:

   PairAtomic (invariant)  no value-changing store of another cpu lands on a half while a cpu is between the loads and the stores of a pair
        access.
   ValueBased (invariant)  every store of a store-exclusive of a pair that succeeds lands on a pair that then holds the values its
        load-exclusive saw.
   Both fail without the lock (NoLock = TRUE: CoreExclNoLock.cfg, CoreExclNoLockValue.cfg; CTest expects the violations), which is what
   they are here for: exclp or casp without PAIR_LOCK.lock(). A plain, exclusive or atomic 64-bit store into one half is not excluded by
   the lock (cpu.h), and is not in the model. Deadlock freedom is TLC's own check.

   Assumptions: interleaving semantics (every step atomic, sequentially consistent: the code uses SeqCst host atomics); one thread per cpu;
   armu_cpu_clear_exclusive is called outside a run, so it is a step of the cpu's own thread (Event); the address of an access is valid or
   it faults before any shared access.
   Bounds: the cpus and the values of a .cfg; every behaviour of that many cpus over those values, of any length. *)
EXTENDS Naturals, FiniteSets, TLC

CONSTANTS Cpus, Vals, None,
          NoLock     \* FALSE for the code as it is; TRUE: exclp and casp do not take PAIR_LOCK (the CoreExclNoLock*.cfg files)

Cells == {"s", "lo", "hi"}
SingleAddrs == {"s"}
Cover(a) == IF a = "pair" THEN {"lo", "hi"} ELSE {a}
InCS == {"lp_lo", "lp_hi", "cp_lo", "cp_hi", "cp_w0", "cp_w1"}

VARIABLES
  mem,       \* the three doublewords
  lock,      \* PAIR_LOCK: its holder or None
  pc,        \* per cpu: "ready" between instructions, else the next host access of its pair instruction
  mon,       \* per cpu: Ctx::mon_ok, mon_addr, mon_val, mon_val2
  loc,       \* per cpu: operands and loaded halves of the pair instruction in progress
  dirty,     \* ghost, per cpu: another cpu changed a half since this cpu took the pair lock
  bad        \* ghost: names of the properties a step broke

vars == <<mem, lock, pc, mon, loc, dirty, bad>>
NoLoc == [e0 |-> 0, e1 |-> 0, n0 |-> 0, n1 |-> 0, t0 |-> 0, sx |-> FALSE]

Init ==
  /\ mem = [a \in Cells |-> 0]
  /\ lock = None
  /\ pc = [c \in Cpus |-> "ready"]
  /\ mon = [c \in Cpus |-> [ok |-> FALSE, addr |-> "s", v |-> 0, v2 |-> 0]]
  /\ loc = [c \in Cpus |-> NoLoc]
  /\ dirty = [c \in Cpus |-> FALSE]
  /\ bad = {}

\* The ghosts after cpu w stores v into cell a.
Stored(w, a, v) ==
  dirty' = [c \in Cpus |-> dirty[c] \/ (c # w /\ mem[a] # v /\ a \in {"lo", "hi"} /\ pc[c] \in InCS)]

\* excl, load: ldxr / ldaxr. One host load; the monitor remembers the address and the value.
LoadExcl(c, a) ==
  /\ pc[c] = "ready"
  /\ mon' = [mon EXCEPT ![c] = [ok |-> TRUE, addr |-> a, v |-> mem[a], v2 |-> 0]]
  /\ UNCHANGED <<mem, lock, pc, loc, dirty, bad>>

\* excl, store: stxr / stlxr. The monitor is consumed; if it matches the address, one compare_exchange against the remembered value.
StoreExcl(c, a, v) ==
  /\ pc[c] = "ready"
  /\ mon' = [mon EXCEPT ![c].ok = FALSE]
  /\ IF mon[c].ok /\ mon[c].addr = a /\ mem[a] = mon[c].v
       THEN /\ mem' = [mem EXCEPT ![a] = v]
            /\ Stored(c, a, v)
       ELSE UNCHANGED <<mem, dirty>>
  /\ UNCHANGED <<lock, pc, loc, bad>>

\* A single store of any other kind: str (Mem::st), stlr (excl), and the store of cas, swp or ldadd (lse::exec). One host operation.
Store(c, a, v) ==
  /\ pc[c] = "ready"
  /\ mem' = [mem EXCEPT ![a] = v]
  /\ Stored(c, a, v)
  /\ UNCHANGED <<lock, pc, mon, loc, bad>>

\* An event that clears the monitor (finish in run.rs: ARMU_EV_SYSCALL, ARMU_EV_FAULT, ARMU_EV_BREAKPOINT; clrex; armu_cpu_clear_exclusive). A fault of
\* an exclusive or pair instruction is this step: it happens before the lock and before any access. ARMU_EV_YIELD and the others change nothing.
Event(c) ==
  /\ pc[c] = "ready" /\ mon[c].ok
  /\ mon' = [mon EXCEPT ![c].ok = FALSE]
  /\ UNCHANGED <<mem, lock, pc, loc, dirty, bad>>

\* exclp, load of a doubleword pair: PAIR_LOCK.lock().
LoadPair(c) ==
  /\ pc[c] = "ready" /\ (NoLock \/ lock = None)
  /\ lock' = c
  /\ pc' = [pc EXCEPT ![c] = "lp_lo"]
  /\ dirty' = [dirty EXCEPT ![c] = FALSE]
  /\ UNCHANGED <<mem, mon, loc, bad>>
\* lo.load
LpLo(c) ==
  /\ pc[c] = "lp_lo"
  /\ loc' = [loc EXCEPT ![c].t0 = mem["lo"]]
  /\ pc' = [pc EXCEPT ![c] = "lp_hi"]
  /\ UNCHANGED <<mem, lock, mon, dirty, bad>>
\* hi.load, the guard is dropped, the monitor remembers the pair.
LpHi(c) ==
  /\ pc[c] = "lp_hi"
  /\ lock' = None
  /\ mon' = [mon EXCEPT ![c] = [ok |-> TRUE, addr |-> "pair", v |-> loc[c].t0, v2 |-> mem["hi"]]]
  /\ bad' = bad \cup (IF dirty[c] THEN {"PairAtomic"} ELSE {})
  /\ loc' = [loc EXCEPT ![c] = NoLoc]
  /\ pc' = [pc EXCEPT ![c] = "ready"]
  /\ UNCHANGED <<mem, dirty>>

\* exclp, store of a doubleword pair (sx = TRUE: the monitor is consumed and gives the expected pair; without a matching monitor the
\* instruction fails without touching the lock), and lse::casp of doublewords (sx = FALSE: the expected pair comes from registers).
ComparePair(c, sx, e0, e1, n0, n1) ==
  /\ pc[c] = "ready"
  /\ IF sx
       THEN /\ mon' = [mon EXCEPT ![c].ok = FALSE]
            /\ e0 = mon[c].v /\ e1 = mon[c].v2
       ELSE mon' = mon
  /\ IF sx /\ ~(mon[c].ok /\ mon[c].addr = "pair")
       THEN UNCHANGED <<lock, pc, loc, dirty>>
       ELSE /\ (NoLock \/ lock = None)
            /\ lock' = c
            /\ pc' = [pc EXCEPT ![c] = "cp_lo"]
            /\ loc' = [loc EXCEPT ![c] = [e0 |-> e0, e1 |-> e1, n0 |-> n0, n1 |-> n1, t0 |-> 0, sx |-> sx]]
            /\ dirty' = [dirty EXCEPT ![c] = FALSE]
  /\ UNCHANGED <<mem, bad>>
\* lo.load
CpLo(c) ==
  /\ pc[c] = "cp_lo"
  /\ loc' = [loc EXCEPT ![c].t0 = mem["lo"]]
  /\ pc' = [pc EXCEPT ![c] = "cp_hi"]
  /\ UNCHANGED <<mem, lock, mon, dirty, bad>>
\* hi.load and the comparison; a pair that differs ends the instruction and drops the guard.
CpHi(c) ==
  /\ pc[c] = "cp_hi"
  /\ IF loc[c].t0 = loc[c].e0 /\ mem["hi"] = loc[c].e1
       THEN /\ pc' = [pc EXCEPT ![c] = "cp_w0"]
            /\ UNCHANGED <<lock, loc>>
       ELSE /\ lock' = None
            /\ loc' = [loc EXCEPT ![c] = NoLoc]
            /\ pc' = [pc EXCEPT ![c] = "ready"]
  /\ UNCHANGED <<mem, mon, dirty, bad>>
\* lo.store
CpW0(c) ==
  /\ pc[c] = "cp_w0"
  /\ mem' = [mem EXCEPT !["lo"] = loc[c].n0]
  /\ Stored(c, "lo", loc[c].n0)
  /\ bad' = bad \cup (IF loc[c].sx /\ mem["lo"] # loc[c].e0 THEN {"ValueBased"} ELSE {})
  /\ pc' = [pc EXCEPT ![c] = "cp_w1"]
  /\ UNCHANGED <<lock, mon, loc>>
\* hi.store, the guard is dropped: the pair instruction succeeded.
CpW1(c) ==
  /\ pc[c] = "cp_w1"
  /\ mem' = [mem EXCEPT !["hi"] = loc[c].n1]
  /\ Stored(c, "hi", loc[c].n1)
  /\ lock' = None
  /\ bad' = bad \cup (IF dirty[c] THEN {"PairAtomic"} ELSE {}) \cup (IF loc[c].sx /\ mem["hi"] # loc[c].e1 THEN {"ValueBased"} ELSE {})
  /\ loc' = [loc EXCEPT ![c] = NoLoc]
  /\ pc' = [pc EXCEPT ![c] = "ready"]
  /\ UNCHANGED mon

Next ==
  \E c \in Cpus :
    \/ \E a \in SingleAddrs : LoadExcl(c, a) \/ (\E v \in Vals : StoreExcl(c, a, v) \/ Store(c, a, v))
    \/ Event(c)
    \/ LoadPair(c) \/ LpLo(c) \/ LpHi(c)
    \/ (\E sx \in BOOLEAN, e0, e1, n0, n1 \in Vals : ComparePair(c, sx, e0, e1, n0, n1))
    \/ CpLo(c) \/ CpHi(c) \/ CpW0(c) \/ CpW1(c)
Spec == Init /\ [][Next]_vars

PairAtomic == "PairAtomic" \notin bad
ValueBased == "ValueBased" \notin bad
CpuSymmetry == Permutations(Cpus)
=============================================================================
