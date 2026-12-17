------------------------------ MODULE CoreJit ------------------------------
(* Compiled code on several workers of a shared memory (cfg(armuser_shared_memory); include/armuser/jit.h, Workers and Forgetting): the numbers
   of the workers, the map of the slots of compiled code, each worker's function table, the slot and the bytes of each worker in a decoded page,
   the installed modules and each worker's records of them, as crates/core/src/engine.rs (slots_take and the other functions of the slots),
   jit/mod.rs (enter, installed, look, drain, release, freed, redo), jit/container.rs (compile_page, link_body), jit/control.rs (quiet, sweep,
   forget, drop_modules, enable, disable, install, look_again, clear, after_restore, worker_end, forget_worker), engine/slots.rs (give_back)
   and crates/core/armuser_jit.js (armu_jit_worker,
   armu_aot_install_modules, armu_jit_load, armu_jit_release, armu_aot_compare) do it.

   GroupTake models a two-page promotion with one slot per page. CoreJitGroups
   models the shared byte charge, replacement credit and rollback of such a load.

   WHAT THIS IS. A model written by reading the code at the head of its branch, not a proof of the code: a change to those functions changes
   the steps here, in the same pull request. Each thread is a worker that runs cpus (a runner, one cpu per engine) or a thread that runs none
   (FreeOnly); every thread may make the engine calls. A step is one critical section of an engine's mu or of SLOTS.lock, one atomic access of
   shared memory outside them, or a call of the host on the thread's own table, which no other thread reads. Where the code holds mu across
   several of those steps (quiet to the end of its call; collect across the releases of the pages it frees), mu[e] names the holder. A step
   that touches nothing another thread reads is joined to the step after it (the choice to enter, the return of compiled code without links
   or redo); a check point without ATTN_CODE is left out with one page, where it changes nothing (CurFresh).

   The trace compares prefixes, with aggregate raises, no link or worker-end
   observations and successful pair loads only. CoreLoader separately models
   waiting in a loader callback. The refusal cache and freed counter are abstract.

   load_empty reports a successful load without filling the worker table.
   forget_charge omits the byte count. skip_raise retires without attention.
   group_mod admits an installed neighbour, group_twice returns the aborted
   span twice, and group_early swaps the neighbour before loading its table.

   Properties selected by configurations:
   NoViolation   viol stays empty: CallsFilled, CallsMatch and ReleasesOwned together. A step adds
     call_empty    a worker calls compiled code (jit_call, or a link) through a slot that is empty in its own table (CallsFilled);
     call_wrong    it finds code there that was not made from the words of the decoded page it enters, for the header of that page's engine
                   (CallsMatch);
     rel_span      a release (slots_release) of a span whose slots are not all in use by the worker whose page or module held them: the
                   precondition the code relies on in Slots::release (engine/slots.rs), "the slots of one release are all one worker's" (ReleasesOwned).
   NumbersApart  no two threads hold the same number (a number is held while the pair of words holds the thread's token, jit.h armu_jit_worker).
   NumbersOfRunners  only a thread that ran a cpu has a number.
   SlotsAddUp    a slot is in use in the map exactly when one holder has it: one worker's own code of one decoded page (its slot and its bytes),
                 the instance of the module of one worker in one engine, a thread between slots_take and the store of the slot, or a thread
                 that is to release it; its owner in the map is that worker.
   RefsSound     a slot a decoded page names for a worker is in use by that worker, for the page's own code or for the worker's instance of the
                 module of the page's engine.
   TablesMatchMap  a thread that holds a number has code in its table only at a slot in use by that number or pending for it.
   PendingFree   a slot pending for its owner is not in use by that owner: every other worker may take it at once, before the owner drains it
                 (the probe pending_taken shows one taken).
   CurFresh      a cpu that runs without ATTN_CODE has its cursor at the page of the table, or none.
   Liveness (BusySpec: runners keep running and entering compiled code):
   InstallRuns   a runner that installed the engine's bundle, while the page's words stay those of the bundle, runs the bundle's code.
   Deadlock freedom is TLC's own check; a step that the code cannot fail to take and that the model leaves disabled shows as a deadlock.
   Probes: NotProbed is violated when the state or the event ProbeTag names is reached (CoreJitReach*.cfg), which shows that the antecedent
   of a property or a path of the code is reached with those constants.

   The steps (thread t, pc[t]):
   StartRun        Running and Pin::new (engine.rs, Gate::enter), no lock: refused (ARMU_ERR_BUSY, no step) while a call holds the cpu; the
                   cursor keeps the page of the last run unless ATTN_CODE is up.
   Fetch           a page in the slot of the direct region (no lock), or decoded under mu (memory.rs, fetch_slow).
   GuestStore      a store over code (memory.rs, invalidate_pages): under mu the page is retired and every cpu told (ATTN_CODE); no collect.
   CheckPoint      Pin::checkpoint (engine.rs): the attention word, no lock; with ATTN_CODE the pass and collect under mu (MuGuard::pass).
   EndRun, r_end   Drop for Running (engine.rs): running goes down; with retired pages, collect under mu.
   collect         MuGuard::collect (engine.rs): a retired page that no running cpu owes a pass is freed, and free_page (engine.rs)
                   releases each worker's own slot (jit/mod.rs, freed), mu held across the releases.
   rq, rg          release (jit/mod.rs) through slots_release (engine.rs) and Slots::release (engine/slots.rs): rq is Worker::known
                   (slots_worker, Slots::worker: a read of the pair of the number the thread kept, or a hold of SLOTS.lock, that reads
                   nothing another thread changes) and the first hold of
                   Slots::release (release_in), which marks the slots of another worker pending and free; rg the empty of the host
                   (armu_jit_release, armuser_jit.js) in the caller's table and the second hold (Slots::give) over the whole span, when the
                   caller owned one of its slots.
   EnterStart      the run loop enters the page under the cursor, with the step that follows: the first entry of a run asks for the
                   number (Mem::jit_worker -> slots_worker(true): the pair of the number the thread kept, or armu_jit_worker,
                   armuser_jit.js, in one hold of SLOTS.lock; cached for the run), a later one is e_load.
   e_load          enter (jit/mod.rs): slot.load.
   e_drain         drain (jit/mod.rs; Slots::drain, engine/slots.rs): PENDING.load and, under SLOTS.lock, the pending bits, each emptied in the table.
   e_look          look (jit/mod.rs): fetch_or of the worker's bit, when the slot read was 0.
   i_find          installed (jit/mod.rs): is_empty and find under mu (two holds of the same index: one step); the module's slot copied.
   i_cmp           armu_aot_compare (armuser_jit.js, armuJitOf): the worker's record at the engine's address, dropped when its serial is not
                   the engine's (armu_jit_engine_serial); ARMU_ERR_STATE without one. armu_jit_load reads the record the same way.
   i_take, i_load, i_give, i_loaded  in installed: slots_take, armu_jit_load of the module, slots_give on a refusal, Installed::loaded under
                   mu. The release at its end needs a load callback that runs a cpu of the engine: not modelled.
   c_check..c_store  the compiler, in enter: compile.load, compile_page (container.rs: slots_take, armu_jit_load and slots_give on a refusal),
                   jit_bytes.store, slot.store. At c_take compile_page may instead find under mu that the table no longer holds the page
                   (memory.rs, fill_whole and holds: a store on another worker retired it): no slot, and slot.store(u32::MAX) (CGone).
   e_store, e_call in enter: slot.store, then jit_call through the worker's own table.
   in              inside compiled code: back to the run loop, a link, or a MISS.
   l_call          a link (container.rs, link_body): must_stop (the attention word) and the load of another page's slot at jit_off
                   (jit/mod.rs) in one step, then the call through the own table: no drain between.
   x_take..x_bytes redo (jit/mod.rs): compile.load and jit_bytes.load, compile_page, slot.swap, jit_bytes.store, the release of the old
                   own slot. At x_take compile_page may find the page gone as at c_take: no slot, and nothing stored (XGone).
   Call            armu_jit_enable (control.rs, enable), armu_jit_disable (disable), armu_aot_install_modules (armuser_jit.js) and through
                   it armu_aot_install (control.rs, install) or, with no module, armu_aot_clear (clear). install compares the index under
                   mu: a worker joining the same index without a loaded instance does look_again in that hold. Replacing a loaded
                   instance or installing a different index releases mu and goes to
                   q_check. quiet (Quiet1: lock, the running flags, collect) begins the other calls and q_check; q_hold holds every cpu of the
                   engine one by one (MuGuard::hold), or lets them all go and returns ARMU_ERR_BUSY when one runs; then sweep:
                   for each page and worker forget (q_fs: slot.swap; q_fb: jit_bytes.swap and the release), q_fl the looked bits,
                   q_raise ATTN_CODE (the end of sweep); q_drop drop_modules; q_end the new index or setting, the cpus let go and the end of the hold
                   of mu;
                   the record of armu_aot_install_modules is written or deleted when armu_aot_install returns (armuser_jit.js, armu_aot_install_modules).
   EngineFree, ef  armu_engine_free (engine.rs), with no cpu and no call of the engine (A2): every page with its own slots, then the
                   modules (control.rs, engine_freed). EngineNew: armu_engine_new at the same address.
   HostRetire      an unmap or protect of a page of code (memory.rs, publish and quiesce): retire, raise, collect, then the wait.
   WorkerEnd, g_eng, g_zero  armu_jit_worker_end (control.rs, worker_end) of an idle thread with a number: Worker::known (Slots::give_back,
                   one hold of SLOTS.lock; a thread whose number went empties its range and is done); g_eng forget_worker of each engine of
                   the list (engine.rs, each_engine) in any order, under its mu: the slot, the bytes and the look of the number in every page of
                   the engine, the instances of its modules, each released, mu held across the releases; g_zero the pair zeroed under SLOTS.lock
                   if it holds the thread's token.
                   The lock of the list keeps armu_engine_new and armu_engine_free out from the first g_eng to g_zero; an engine being freed
                   is out of the list. The thread then ends with its table and its records, and stands for a worker that starts later.
   Restore         armu_jit_after_restore (control.rs) of every engine, armu_jit_forget_slots and armu_jit_slots, in one step, while no thread
                   is in the core but those in armu_jit_worker_end between two engines (g_eng, g_zero), which hold no engine's mu: sweep without
                   telling the host, drop the modules, collect, the map and the numbers go, the range is given again.
                   Not modelled, argued: the code also lets armu_jit_after_restore of one engine run while armu_jit_worker_end releases under
                   the mu of another (rq). The first after_restore forgets the range, which armu_jit_slots gives again only after
                   armu_jit_after_restore of every engine (jit.h), so after that of the engine whose mu the end holds; the releases meanwhile
                   find no range and free nothing, and the ending worker, whose number went, empties its range in its own table.
                   after_restore holds the cpus of its engine as quiet does; under A2 no run starts meanwhile, and one that did would be
                   refused, which is no step.

   Mut names behaviours the code avoids; each makes TLC find a violation (CoreJitMut*.cfg), which shows the property can fail:
   counter         numbers from a counter that armu_jit_forget_slots resets, a worker keeping its number in its own memory (NumbersApart);
   no_look_again   install with the same index returns without look_again (InstallRuns);
   pending_held    a slot released for its owner stays in use until the owner drains it (PendingFree);
   free_takes      release asks for the worker with take (Worker::here): a thread that only frees takes a number (NumbersOfRunners);
   release_here    slots_release empties every slot in the calling thread's table, whoever owns it (TablesMatchMap);
   quiet_race      quiet without the hold, as the code was before it (a defect then): a run that starts after the check of quiet runs
                   while the call sweeps, drops the modules and installs. It breaks CallsFilled (enter loads the worker's slot of the page,
                   forget releases it, drain empties it, and jit_call calls through the empty slot), SlotsAddUp (the compiler or redo stores
                   the page's bytes and slot between the two swaps of forget, which leaves the new slot to a page whose bytes are 0) and
                   ReleasesOwned (forget releases the slot of the module's instance as the page's own code, and drop_modules again);
   end_keeps_cells  armu_jit_worker_end zeroes the pair without forget_worker: a worker that takes the number later finds the old worker's
                   slot in a page and calls it through its own table, where it is empty (CallsFilled);
   end_zeroes_any  armu_jit_worker_end zeroes the pair whoever holds it: after a Restore beside the end, a worker that took the number
                   loses it, and a third that takes it calls the second's slot through its own table, where it is empty (CallsFilled);
   end_sweeps_any  forget_worker sweeps the cells of the number whoever holds it: after a Restore beside the end, it empties the cells of a
                   worker that took the number while that worker compiles, which leaves a page naming a slot with bytes 0 (SlotsAddUp);
   engine_by_addr  a worker's record found by the engine's address alone, as before the serial (a defect then): an engine freed and another
                   made at that address with another header meets the record of the first, and runs its module (CallsMatch).

   Assumptions:
   A1 Interleaving semantics, every step atomic and sequentially consistent (the words shared outside the locks are SeqCst atomics or Relaxed
      ones that one worker alone writes outside a sweep: a page's slot and bytes of a worker; control.rs, look_again: "No other thread writes w's slot of a page").
   A2 The embedder keeps the contract of jit.h and cpu.h: armu_engine_free with no cpu of the engine running and no call of it under way,
      armu_jit_after_restore before any cpu runs (every thread idle here, or in armu_jit_worker_end between two engines; Restore above), the
      calls not from inside a run.
   A3 Every engine runs the same program: the words (page, version) are the same in every engine. A bundle holds one module of ModCount functions.
      ModPages gives their pages in slot order, at version 0, made for the header of the bundle's number (Headers = Bundles); a worker installs only
      the bundle of the engine's header (armuJitEntries refuses others).
   A4 The hotness threshold is 0 and a MISS may redo at once (REDO); the budget of emitted bytes, recording, the counters and the flag
      jit.on (run.rs, jit_enter: the model enters with it down too, and then refuses as the compiler does when it is off) are not modelled.
   A5 The wait of an unmap or protect ends when every cpu that ran at the change has taken ATTN_CODE or stopped (quiesce compares
      generations; the model has none). The lifetime of decoded pages is CoreMap.tla's: here a page is freed when no running cpu owes a pass.
   A6 Fairness as in CoreMap.tla: starting a run is never forced (FairSpec); BusySpec adds it for the runners, for InstallRuns.
   A7 A restore puts back a snapshot of the same memory: what the steps keep in the module's memory stays, and Restore makes the changes
      after_restore and forget_slots make.
   A8 With HostRefuses a worker without a number may fail to claim one (EWorker1).
      armu_jit_load (armuser_jit.js) may refuse any load (an instantiation that throws) when HostRefuses; it always refuses a slot that is
      not empty. Its other refusals (a slot out of the range, an unknown module, the check of the element segments) are such a refusal here.
   Not modelled: a load callback that runs a cpu (the release at the end of installed, jit/mod.rs), two modules for one key, armu_aot_clear called directly (the
   record stays), the C call armu_aot_install without the library, jit.on, redo of a page reached through the page map, and the calls
   of cpu.h other than armu_cpu_run that hold a cpu (armu_cpu_clear_exclusive, armu_sysreg_read, armu_sysreg_write, armu_event_text: engine.rs,
   Gate::enter_call), which touch no compiled code and wait out a hold of the cpu rather than refuse (Loom: a_call_beside_a_hold_is_not_lost). A thread
   with several releases to make may release in any order.
   The jit-trace tests record twelve shared-memory worker runs on wasm32. CoreJitTrace.tla checks prefixes against this model.
   Bounds: the constants of a .cfg. MaxStores (guest stores and unmaps), MaxCalls, MaxRestores, MaxNew (engines made again) and MaxRedo bound the
   events; versions go up to MaxVer; Decoded is the pool of decoded pages (a fetch without a free one does not happen). *)
EXTENDS Integers, FiniteSets, TLC

CONSTANTS Threads, FreeOnly, Nums, Slots, Pages, Decoded, MaxVer, Engines, Headers, ModCount, MaxNew, MaxStores, MaxCalls, Calls,
          MaxRestores, MaxRedo, Compile, Links, HostRefuses, Avoid, Mut, NoT,
          Track,     \* TRUE: the ghost lastc follows the calls (for InstallRuns); FALSE keeps it "none"
          ProbeTag   \* the state or event NotProbed looks for, or "none"

GroupPairs == FALSE
Defects == {}
M(x) == x \in Mut
A(x) == x \in Avoid
ASSUME Avoid \subseteq Defects
ASSUME Mut \subseteq {"counter", "no_look_again", "pending_held", "free_takes", "release_here", "quiet_race", "engine_by_addr", "end_keeps_cells",
                      "end_zeroes_any", "end_sweeps_any", "group_mod", "group_twice", "group_early", "forget_charge", "skip_raise", "load_empty"}
ASSUME Calls \subseteq {"install", "enable", "disable", "clear", "end"}
ASSUME FreeOnly \subseteq Threads /\ Nums \subseteq Nat /\ Slots = 1..Cardinality(Slots) /\ Decoded \subseteq Nat \ {0}
ASSUME Engines \subseteq Nat \ {0} /\ Headers \subseteq Nat \ {0} /\ ModCount \in Nat \ {0} /\ 1 \in Pages

Runners == Threads \ FreeOnly
\* The cpus: by default one of each runner in every engine, which only that runner runs (AnyCpu FALSE). The trace check (CoreJitTrace.tla)
\* overrides both: the cpus cpu_new makes and cpu_free frees (CpuNew, CpuFree), which any thread may run, one at a time.
Cpus == Runners
AnyCpu == FALSE
NoN == -1        \* no number (u32::MAX from armu_jit_worker)
Unset == -2      \* Mem::worker before the first entry of the run
MAX == -1        \* a page's slot u32::MAX: refused; 0: not looked at yet
NoD == 0
NoB == 0
NoE == 0
Min(S) == CHOOSE x \in S : \A y \in S : x <= y
Span(f, k) == f .. (f + k - 1)

Code(k, g, v, h) == [k |-> k, g |-> g, v |-> v, h |-> h]
Empty == Code("none", 0, 0, 0)
\* The trace check supplies the bundle's index in function order. A zero denotes a page outside the trace.
ModPages == [i \in 1..ModCount |-> i]
HasModPage(g) == \E i \in DOMAIN ModPages : ModPages[i] = g
PageSlot(base, g) == base + (CHOOSE i \in DOMAIN ModPages : ModPages[i] = g) - 1
FreePage == [e |-> NoE, st |-> "free", g |-> 1, v |-> 0, jit |-> [n \in Nums |-> 0], own |-> [n \in Nums |-> FALSE], looked |-> {}, owe |-> {}]
NoLoc == [e |-> NoE, w |-> Unset, idx |-> 0, s |-> 0, n |-> 0, ms |-> 0, ws |-> {}, q |-> {}, ret |-> "idle", unl |-> FALSE, k |-> "none",
          sp |-> {}, sn |-> {}, fi |-> 0, ob |-> FALSE, d2 |-> NoD]
NewEng(h, sr) == [alive |-> TRUE, hdr |-> h, idx |-> NoB, comp |-> Compile, mod |-> [n \in Nums |-> 0], ser |-> sr, held |-> {},
                   cpus |-> IF AnyCpu THEN {} ELSE Cpus]
\* A worker's record of what it installed for an engine address: the bundle and the serial of the engine (armu_jit_engine_serial).
NoRec == [b |-> NoB, s |-> 0]

VARIABLES
  numbers,   \* NUMBERS: the token (the thread) each number's pair holds, or NoT
  next,      \* the counter of the mutation counter
  num,       \* per thread, armuJitWorker: the number it claimed, or NoN
  tab,       \* per thread, its function table over the range of slots
  rec,       \* per thread and engine address, armuJitEngines: the bundle installed and the engine's serial, or NoRec
  used,      \* SlotRange::words: the slots in use
  owner,     \* SlotRange::owner: zeroed by slots_set, written by slots_take, never cleared
  pend,      \* SlotRange::pending, per number
  pbits,     \* PENDING
  eng,       \* per engine address: alive, header, installed index (a bundle or NoB), compile, Module::slot per number, the serial,
             \* the cpus a call holds (Held), the cpus of the engine
  words,     \* per engine and guest page: the version of its words
  pg,        \* the decoded pages: engine, state, page, version, slot and bytes (own) per number, looked bits, the cpus that owe a pass
  tbl,       \* per engine, the decoded page of each guest page (the slot of the direct region), or NoD
  runE,      \* per thread, the engine whose cpu it runs (CpuShared::running), or NoE
  attn,      \* per engine, the cpus with ATTN_CODE raised
  cur,       \* per cpu and engine, the cursor of the cpu; outside a run, the page Running::kept notes
  runC,      \* per thread, the cpu it runs, or last ran
  pc, loc,   \* each thread's step and its locals
  mu,        \* per engine, the holder of mu across steps, or NoT
  cnt,       \* the events so far
  ran,       \* ghost: the threads that ran a cpu
  lastc,     \* ghost: the kind of code each thread called last
  viol,      \* ghost: the properties a step broke
  seen,      \* ghost: the event ProbeTag names, once a step made it
  relE       \* ghost: per slot, the engine of the release that left it pending (for ProbeTag "drain_cross" only)

vars == <<numbers, next, num, tab, rec, used, owner, pend, pbits, eng, words, pg, tbl, runE, attn, cur, pc, loc, mu, cnt, ran, lastc, viol,
          seen, relE, runC>>
workerv == <<numbers, next, num, tab>>
slotv == <<used, owner, pend, pbits>>
\* With the ghosts, runC, which only StartRun writes.
ghostv == <<ran, lastc, viol, seen, relE, runC>>

Init ==
  /\ numbers = [n \in Nums |-> NoT] /\ next = 0 /\ num = [t \in Threads |-> NoN]
  /\ tab = [t \in Threads |-> [s \in Slots |-> Empty]] /\ rec = [t \in Threads |-> [e \in Engines |-> NoRec]]
  /\ used = {} /\ owner = [s \in Slots |-> 0] /\ pend = [n \in Nums |-> {}] /\ pbits = {}
  /\ eng \in [Engines -> {NewEng(h, 0) : h \in Headers}]
  /\ words = [e \in Engines |-> [g \in Pages |-> 0]] /\ pg = [d \in Decoded |-> FreePage] /\ tbl = [e \in Engines |-> [g \in Pages |-> NoD]]
  /\ runE = [t \in Threads |-> NoE] /\ attn = [e \in Engines |-> {}] /\ cur = [c \in Cpus |-> [e \in Engines |-> NoD]]
  /\ pc = [t \in Threads |-> "idle"] /\ loc = [t \in Threads |-> NoLoc] /\ mu = [e \in Engines |-> NoT]
  /\ cnt = [st |-> 0, cl |-> 0, rs |-> 0, en |-> 0, rd |-> 0] /\ ran = {} /\ lastc = [t \in Threads |-> "none"] /\ viol = {}
  /\ seen = {} /\ relE = [s \in Slots |-> NoE] /\ runC = [t \in Threads |-> NoT]

----------------------------------------------------------------------------
Goto(t, p) == pc' = [pc EXCEPT ![t] = p]
Idle(t) == pc[t] = "idle"
At(t, p) == pc[t] = p
E(t) == loc[t].e
W(t) == loc[t].w
C(t) == runC[t]
D(t) == cur[C(t)][E(t)]
Running(e) == {t \in Threads : runE[t] = e}
RunC(e) == {runC[t] : t \in Running(e)}
Live(e) == {d \in Decoded : pg[d].st # "free" /\ pg[d].e = e}
Retd(e) == {d \in Decoded : pg[d].st = "retired" /\ pg[d].e = e}
InTbl(e) == {tbl[e][g] : g \in Pages} \ {NoD}
Probe(tag) == seen' = seen \cup ({tag} \cap {ProbeTag})
Busy(u, e) == ~Idle(u) /\ loc[u].e = e
\* armuJitOf: the record of thread t at the address e, when it is of the engine there; with engine_by_addr, whatever engine it was of.
Of(t, e) == IF M("engine_by_addr") \/ rec[t][e].s = eng[e].ser THEN rec[t][e] ELSE NoRec
\* The record armu_aot_install_modules writes for e.
RecOf(e) == [b |-> eng[e].hdr, s |-> eng[e].ser]

\* Slots::worker for thread t, which keeps its number (num[t], the thread's keys: api.rs, JsWorker): the number when its pair holds t's token,
\* read without the lock; none, without the lock, when the host refused t while every pair was taken and no pair was freed since (Slots::freed,
\* which advances under SLOTS.lock until saturation disables refusal caching: free is still {} for a cached refusal); else armu_jit_worker under SLOTS.lock: the
\* number, and the new numbers, num, next and tab.
\* A thread whose pair no longer holds its token empties its range and claims again; the first free pair wins.
Ask(t, take) ==
  IF M("counter") THEN
    IF num[t] # NoN THEN [n |-> num[t], numbers |-> numbers, num |-> num, next |-> next, tab |-> tab]
    ELSE IF take /\ next \in Nums THEN [n |-> next, numbers |-> numbers, num |-> [num EXCEPT ![t] = next], next |-> next + 1, tab |-> tab]
    ELSE [n |-> NoN, numbers |-> numbers, num |-> num, next |-> next, tab |-> tab]
  ELSE
    LET lost == num[t] # NoN /\ numbers[num[t]] # t
        tab1 == IF lost THEN [tab EXCEPT ![t] = [s \in Slots |-> Empty]] ELSE tab
        free == {k \in Nums : numbers[k] = NoT}
    IN IF num[t] # NoN /\ ~lost THEN [n |-> num[t], numbers |-> numbers, num |-> num, next |-> next, tab |-> tab]
       ELSE IF take /\ free # {}
         THEN [n |-> Min(free), numbers |-> [numbers EXCEPT ![Min(free)] = t], num |-> [num EXCEPT ![t] = Min(free)], next |-> next, tab |-> tab1]
         ELSE [n |-> NoN, numbers |-> numbers, num |-> [num EXCEPT ![t] = NoN], next |-> next, tab |-> tab1]

\* The releases of the own slots of the pages D, one span <<slot, count, number>> each (freed, forget: one slot of one worker).
OwnRel(DD) == {<<pg[x[1]].jit[x[2]], 1, x[2]>> : x \in {y \in DD \X Nums : pg[y[1]].own[y[2]] /\ pg[y[1]].jit[y[2]] \in Slots}}
ModRel(e) == {<<eng[e].mod[n], ModCount, n>> : n \in {x \in Nums : eng[e].mod[x] # 0}}

\* The locals once a release queue is done, on the way to l.ret.
After(l) == IF l.ret = "idle" THEN NoLoc
            ELSE IF l.ret = "c_bytes" THEN [NoLoc EXCEPT !.e = l.e, !.w = l.w, !.s = l.ms]
            ELSE IF l.ret = "run" THEN [NoLoc EXCEPT !.e = l.e, !.w = l.w]
            ELSE [l EXCEPT !.q = {}, !.ret = "idle", !.unl = FALSE, !.s = 0, !.n = 0]
\* Release the spans Q, then go on to ret; unl: the hold of mu that the releases are in ends with them. The caller sets mu.
StartQ(t, l, Q, ret, unl) ==
  IF Q = {} THEN /\ Goto(t, ret) /\ loc' = [loc EXCEPT ![t] = After([l EXCEPT !.ret = ret])]
  ELSE /\ Goto(t, "rq") /\ loc' = [loc EXCEPT ![t] = [l EXCEPT !.q = Q, !.ret = ret, !.unl = unl]]
Cont(t, l, Q) ==
  IF Q # {} THEN /\ Goto(t, "rq") /\ loc' = [loc EXCEPT ![t] = [l EXCEPT !.q = Q, !.s = 0, !.n = 0]] /\ UNCHANGED mu
  ELSE /\ Goto(t, l.ret) /\ loc' = [loc EXCEPT ![t] = After(l)]
       /\ mu' = IF l.unl THEN [mu EXCEPT ![l.e] = NoT] ELSE mu
LockIf(e, t, Q, unl) == mu' = IF Q # {} /\ unl THEN [mu EXCEPT ![e] = t] ELSE mu

\* rq: Worker::known and the first hold of Slots::release for one span of the queue, in any order.
RelMarkR(t, r) ==
  /\ At(t, "rq") /\ r \in loc[t].q
  /\ LET S == Span(r[1], r[2])
         a == Ask(t, M("free_takes"))
         mine == IF M("release_here") THEN S ELSE {s \in S : a.n # NoN /\ owner[s] = a.n}
         other == S \ mine
         q1 == loc[t].q \ {r}
     IN /\ numbers' = a.numbers /\ num' = a.num /\ next' = a.next /\ tab' = a.tab
        /\ viol' = viol \cup (IF \A s \in S : s \in used /\ owner[s] = r[3] THEN {} ELSE {"rel_span"})
        /\ pend' = [n \in Nums |-> pend[n] \cup {s \in other : owner[s] = n}]
        /\ pbits' = pbits \cup {owner[s] : s \in other}
        /\ used' = IF M("pending_held") THEN used ELSE used \ other
        /\ relE' = IF ProbeTag = "drain_cross" THEN [s \in Slots |-> IF s \in other THEN E(t) ELSE relE[s]] ELSE relE
        /\ IF mine # {} THEN /\ Goto(t, "rg") /\ loc' = [loc EXCEPT ![t].q = q1, ![t].s = r[1], ![t].n = r[2]] /\ UNCHANGED mu
           ELSE Cont(t, loc[t], q1)
  /\ UNCHANGED <<owner, rec, eng, words, pg, tbl, runE, attn, cur, cnt, ran, lastc, seen, runC>>
RelMark(t) == \E r \in loc[t].q : RelMarkR(t, r)
\* rg: armu_jit_release over the span in the caller's own table, then slots_give of the span.
RelGive(t) ==
  /\ At(t, "rg")
  /\ LET S == Span(loc[t].s, loc[t].n) IN
       /\ tab' = [tab EXCEPT ![t] = [s \in Slots |-> IF s \in S THEN Empty ELSE tab[t][s]]]
       /\ used' = used \ S
  /\ IF M("group_twice") /\ loc[t].ret = "c_take"
        THEN Cont(t, loc[t], {<<loc[t].s, 2, W(t)>>})
        ELSE Cont(t, loc[t], loc[t].q)
  /\ UNCHANGED <<numbers, next, num, owner, pend, pbits, rec, eng, words, pg, tbl, runE, attn, cur, cnt, ghostv>>

\* The retired pages of e that no running cpu owes a pass, after the pass of the cpus P; the pages with them freed.
Fr(e, pg1) == {d \in Decoded : pg1[d].st = "retired" /\ pg1[d].e = e /\ pg1[d].owe \cap RunC(e) = {}}
Freed(pg1, F) == [d \in Decoded |-> IF d \in F THEN FreePage ELSE pg1[d]]

----------------------------------------------------------------------------
\* Gate::enter and Pin::new: running of the cpu c, then the attention word; a cpu without ATTN_CODE keeps the page its last run ended in.
StartRunC(t, e, c) ==
  /\ Idle(t) /\ t \in Runners /\ eng[e].alive
  /\ c \in eng[e].cpus /\ (AnyCpu \/ c = t) /\ c \notin RunC(e)
  /\ c \notin eng[e].held
  /\ runE' = [runE EXCEPT ![t] = e] /\ ran' = ran \cup {t} /\ runC' = [runC EXCEPT ![t] = c]
  /\ cur' = [cur EXCEPT ![c][e] = IF c \in attn[e] THEN NoD ELSE @]
  /\ Goto(t, "run") /\ loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.e = e]]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, attn, mu, cnt, lastc, viol, seen, relE>>
StartRun(t, e) == \E c \in Cpus : StartRunC(t, e, c)

Fetch(t, g) ==
  /\ At(t, "run") /\ D(t) = NoD
  /\ LET e == E(t) IN
     IF tbl[e][g] # NoD
       THEN /\ cur' = [cur EXCEPT ![C(t)][e] = tbl[e][g]] /\ UNCHANGED <<pg, tbl>>
       ELSE /\ mu[e] = NoT
            /\ \E d \in {x \in Decoded : pg[x].st = "free"} :
                 /\ d = Min({x \in Decoded : pg[x].st = "free"})
                 /\ pg' = [pg EXCEPT ![d] = [FreePage EXCEPT !.e = e, !.st = "live", !.g = g, !.v = words[e][g]]]
                 /\ tbl' = [tbl EXCEPT ![e][g] = d] /\ cur' = [cur EXCEPT ![C(t)][e] = d]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, runE, attn, pc, loc, mu, cnt, ghostv>>

Retired(d) == [pg[d] EXCEPT !.st = "retired", !.owe = Cpus]
GuestStore(t, g) ==
  /\ At(t, "run") /\ cnt.st < MaxStores
  /\ LET e == E(t) IN
     /\ words[e][g] < MaxVer
     /\ words' = [words EXCEPT ![e][g] = @ + 1] /\ cnt' = [cnt EXCEPT !.st = @ + 1]
     /\ IF tbl[e][g] # NoD
          THEN /\ mu[e] = NoT
               /\ pg' = [pg EXCEPT ![tbl[e][g]] = Retired(tbl[e][g])] /\ tbl' = [tbl EXCEPT ![e][g] = NoD] /\ attn' = [attn EXCEPT ![e] = IF M("skip_raise") THEN @ ELSE eng[e].cpus]
          ELSE UNCHANGED <<pg, tbl, attn>>
  /\ UNCHANGED <<workerv, rec, slotv, eng, runE, cur, pc, loc, mu, ghostv>>

\* The pass of the cpu of t and collect, under mu, with the releases of the pages freed; then back to ret.
PassCollect(t, e, l, ret) ==
  LET pg1 == [d \in Decoded |-> IF pg[d].e = e THEN [pg[d] EXCEPT !.owe = @ \ {C(t)}] ELSE pg[d]]
      F == Fr(e, pg1)
      Q == OwnRel(F)
  IN /\ mu[e] = NoT
     /\ pg' = Freed(pg1, F)
     /\ StartQ(t, l, Q, ret, TRUE) /\ LockIf(e, t, Q, TRUE)

\* The swap of the attention word (no lock) and the cursor taken; with ATTN_CODE, the pass under mu is a step of its own (Pass): a raise
\* between the two leaves the bit up for the next check point.
CheckPoint(t) ==
  /\ At(t, "run")
  /\ LET e == E(t) IN
     \* Without ATTN_CODE and with one page, the cursor is the page of the table (CurFresh): a check point changes nothing then.
     /\ (D(t) # NoD /\ Cardinality(Pages) > 1) \/ C(t) \in attn[e]
     /\ attn' = [attn EXCEPT ![e] = @ \ {C(t)}] /\ cur' = [cur EXCEPT ![C(t)][e] = NoD]
     /\ IF C(t) \in attn[e] THEN Goto(t, "pass") ELSE UNCHANGED pc
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, runE, loc, mu, cnt, ghostv>>
Pass(t) ==
  /\ At(t, "pass") /\ PassCollect(t, E(t), loc[t], "run")
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, cnt, ghostv>>

EndRun(t) ==
  /\ At(t, "run")
  /\ runE' = [runE EXCEPT ![t] = NoE] /\ Goto(t, "r_end") /\ loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.e = E(t)]]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, attn, cur, mu, cnt, ghostv>>
RunEnd(t) ==
  /\ At(t, "r_end")
  /\ IF Retd(E(t)) # {}
       THEN LET F == Fr(E(t), pg) Q == OwnRel(F) IN
            /\ mu[E(t)] = NoT /\ pg' = Freed(pg, F) /\ StartQ(t, loc[t], Q, "idle", TRUE) /\ LockIf(E(t), t, Q, TRUE)
       ELSE /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc] /\ UNCHANGED <<pg, mu>>
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, cnt, ghostv>>


----------------------------------------------------------------------------
\* enter (jit/mod.rs). The locals are reset to what the next step needs, so that a value no step reads does not make another state.
UnchangedE == UNCHANGED <<rec, eng, words, tbl, runE, attn, cur, mu, cnt, ran, lastc, viol, relE, runC>>
\* The locals of an entry: the slot read (idx), the slot taken (s), the module's slot found (ms); the engine and the worker of the run stay.
L(t, idx, s, ms) == loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.e = loc[t].e, !.w = loc[t].w, !.idx = idx, !.s = s, !.ms = ms]]
\* Back in the run loop.
Ret(t) == /\ Goto(t, "run") /\ L(t, 0, 0, 0)
\* slot.store(u32::MAX): the page is not entered by this worker again.
Refuse(t) == pg' = [pg EXCEPT ![D(t)].jit[W(t)] = MAX]
\* The first span of k slots free in the map and not pending for w (Slots::take, engine/slots.rs), or 0.
Takeable(w, k) == {f \in Slots : Span(f, k) \subseteq Slots /\ Span(f, k) \cap (used \cup pend[w]) = {}}
Take(t, f, k) == /\ used' = used \cup Span(f, k) /\ owner' = [s \in Slots |-> IF s \in Span(f, k) THEN W(t) ELSE owner[s]]
Give(f, k) == used' = used \ Span(f, k)
SpanEmpty(t, f, k) == \A s \in Span(f, k) : tab[t][s] = Empty
\* The code of the page d's words for its engine.
OwnCode(d) == Code("own", pg[d].g, pg[d].v, eng[pg[d].e].hdr)
CallViol(c, d) == IF c = Empty THEN {"call_empty"} ELSE IF c.g # pg[d].g \/ c.v # pg[d].v \/ c.h # eng[pg[d].e].hdr THEN {"call_wrong"} ELSE {}

\* e_worker: the first entry of the run asks for the worker's number.
EWorker1(t) ==
  /\ \E take \in (IF HostRefuses THEN BOOLEAN ELSE {TRUE}) :
       \* A failed reservation or a retry delay has the effect of a lookup without a claim.
       LET a == Ask(t, take) IN
       /\ numbers' = a.numbers /\ num' = a.num /\ next' = a.next /\ tab' = a.tab
       /\ loc' = [loc EXCEPT ![t].w = a.n] /\ Goto(t, IF a.n = NoN THEN "run" ELSE "e_load")
  /\ UNCHANGED <<slotv, pg, seen>> /\ UnchangedE
ELoad1(t) ==
  /\ LET i == pg[D(t)].jit[W(t)] IN
       IF i = MAX THEN Ret(t) ELSE /\ L(t, i, 0, 0) /\ Goto(t, "e_drain")
  /\ UNCHANGED <<workerv, slotv, pg, seen>> /\ UnchangedE
\* The run loop enters the page under the cursor (the choice to enter touches nothing shared, and is one step with what follows it).
EnterStart(t) == At(t, "run") /\ D(t) # NoD /\ W(t) # NoN /\ IF W(t) = Unset THEN EWorker1(t) ELSE ELoad1(t)
ELoad(t) == At(t, "e_load") /\ ELoad1(t)

\* drain: PENDING.load and, when the worker's bit is up, the pending slots under SLOTS.lock, each emptied in the table. One step: a bit raised
\* after the load is drained at the next entry, as if raised after this step.
EDrain(t) ==
  /\ At(t, "e_drain")
  /\ LET w == W(t) IN
       /\ pbits' = pbits \ {w} /\ pend' = [pend EXCEPT ![w] = {}]
       /\ tab' = [tab EXCEPT ![t] = [s \in Slots |-> IF s \in pend[w] THEN Empty ELSE tab[t][s]]]
       /\ IF M("pending_held") THEN used' = used \ pend[w] ELSE UNCHANGED used
       /\ IF ProbeTag = "drain_cross" /\ \E s \in pend[w] : relE[s] # E(t) THEN Probe("drain_cross") ELSE UNCHANGED seen
  /\ Goto(t, "e_look")
  /\ UNCHANGED <<numbers, next, num, owner, pg, loc>> /\ UnchangedE

\* idx 0: the first entry of this worker looks the page up (look); a later one, or one that found nothing, goes to the compiler.
ELook(t) ==
  /\ At(t, "e_look")
  /\ IF loc[t].idx # 0
       THEN /\ Goto(t, "e_call") /\ UNCHANGED pg
       ELSE /\ pg' = [pg EXCEPT ![D(t)].looked = @ \cup {W(t)}]
            /\ Goto(t, IF W(t) \in pg[D(t)].looked THEN "c_check" ELSE "i_find")
  /\ UNCHANGED <<workerv, slotv, loc, seen>> /\ UnchangedE

IFind(t) ==
  /\ At(t, "i_find") /\ mu[E(t)] = NoT
  /\ LET found == eng[E(t)].idx # NoB /\ HasModPage(pg[D(t)].g) /\ pg[D(t)].v = 0 IN
     \/ /\ found
        /\ L(t, 0, 0, eng[E(t)].mod[W(t)]) /\ Goto(t, "i_cmp")
     \/ /\ ~found
        /\ Goto(t, "c_check") /\ UNCHANGED loc
  /\ UNCHANGED <<workerv, slotv, pg, seen>> /\ UnchangedE

\* armu_aot_compare: ARMU_ERR_STATE without a record at the engine's address.
ICmp(t) ==
  /\ At(t, "i_cmp")
  /\ IF Of(t, E(t)).b = NoB THEN /\ Goto(t, "c_check") /\ L(t, 0, 0, 0)
     ELSE IF loc[t].ms # 0 THEN /\ L(t, PageSlot(loc[t].ms, pg[D(t)].g), 0, 0) /\ Goto(t, "e_store")
     ELSE /\ Goto(t, "i_take") /\ L(t, 0, 0, 0)
  \* armuJitOf drops a record of another engine.
  /\ rec' = [rec EXCEPT ![t][E(t)] = Of(t, E(t))]
  /\ UNCHANGED <<workerv, slotv, pg, seen, eng, words, tbl, runE, attn, cur, mu, cnt, ran, lastc, viol, relE, runC>>

ITake(t) ==
  /\ At(t, "i_take")
  /\ IF Takeable(W(t), ModCount) = {} THEN /\ Goto(t, "c_check") /\ UNCHANGED <<used, owner, loc>>
     ELSE /\ Take(t, Min(Takeable(W(t), ModCount)), ModCount) /\ Goto(t, "i_load") /\ L(t, 0, Min(Takeable(W(t), ModCount)), 0)
  /\ UNCHANGED <<workerv, pend, pbits, pg, seen>> /\ UnchangedE

\* armu_jit_load of the module of the worker's record: refused for a slot that is not empty, and maybe by the host (A8).
ILoad(t) ==
  /\ At(t, "i_load")
  /\ LET s == loc[t].s IN
       \/ /\ SpanEmpty(t, s, ModCount) /\ Of(t, E(t)).b # NoB
          /\ tab' = [tab EXCEPT ![t] = [x \in Slots |-> IF x \in Span(s, ModCount)
                                         THEN Code("mod", ModPages[x - s + 1], 0, Of(t, E(t)).b) ELSE tab[t][x]]]
          /\ Goto(t, "i_loaded")
       \/ /\ ~SpanEmpty(t, s, ModCount) \/ Of(t, E(t)).b = NoB \/ HostRefuses
          /\ Goto(t, "i_give") /\ UNCHANGED tab
  /\ UNCHANGED <<numbers, next, num, slotv, pg, loc, seen>> /\ UnchangedE

\* Give back the slots. With HostRefuses, also allow local backoff: the worker
\* interprets this entry and can look again. The length of the delay is abstract.
IGive(t) ==
  /\ At(t, "i_give")
  /\ Give(loc[t].s, ModCount)
  /\ \/ /\ Goto(t, "c_check") /\ L(t, 0, 0, 0) /\ UNCHANGED pg
     \/ /\ HostRefuses /\ Ret(t)
        /\ pg' = [pg EXCEPT ![D(t)].looked = @ \ {W(t)}]
  /\ UNCHANGED <<workerv, owner, pend, pbits>> /\ Probe("i_give") /\ UnchangedE

\* Installed::loaded under mu. The worker's instance cannot be there already in the model (no load callback runs a cpu): with one, this step
\* would be disabled and TLC would report a deadlock.
ILoaded(t) ==
  /\ At(t, "i_loaded") /\ mu[E(t)] = NoT /\ eng[E(t)].mod[W(t)] = 0
  /\ eng' = [eng EXCEPT ![E(t)].mod[W(t)] = loc[t].s] /\ L(t, PageSlot(loc[t].s, pg[D(t)].g), 0, 0) /\ Goto(t, "e_store")
  /\ UNCHANGED <<workerv, slotv, pg, rec, words, tbl, runE, attn, cur, mu, cnt, ghostv>>

\* The compiler, or slot.store(u32::MAX) without it.
CCheck(t) ==
  /\ At(t, "c_check")
  /\ IF eng[E(t)].comp THEN /\ Goto(t, "c_take") /\ UNCHANGED <<pg, loc>>
     ELSE /\ Refuse(t) /\ Ret(t)
  /\ UNCHANGED <<workerv, slotv, seen>> /\ UnchangedE
\* Bounded compile_group. A run pins both selected pages through the
\* swaps even if a store retires one after fill_whole. The ordinary CTake
\* remains possible (threshold, alignment and budget are abstract).
GroupTake(t, d) ==
  /\ GroupPairs /\ At(t, "c_take") /\ d # D(t) /\ d \in Live(E(t))
  /\ pg[d].jit[W(t)] \in Slots /\ (pg[d].own[W(t)] \/ M("group_mod"))
  /\ Takeable(W(t), 2) # {}
  /\ LET f == Min(Takeable(W(t), 2)) IN
       /\ Take(t, f, 2) /\ Goto(t, IF M("group_early") THEN "g_swap" ELSE "g_load")
       /\ loc' = [loc EXCEPT ![t].ms = f, ![t].d2 = d]
  /\ UNCHANGED <<workerv, pend, pbits, pg, seen>> /\ UnchangedE
GroupLoad(t) ==
  /\ At(t, "g_load")
  /\ LET f == loc[t].ms IN
       /\ SpanEmpty(t, f, 2)
       /\ tab' = [tab EXCEPT ![t][f] = OwnCode(D(t)), ![t][f+1] = OwnCode(loc[t].d2)]
  /\ Goto(t, "g_swap")
  /\ UNCHANGED <<numbers, next, num, slotv, pg, loc, seen>> /\ UnchangedE
\* No charge account available after load. Return both entries through
\* the ordinary release queue and retry compilation of the first page.
GroupAbort(t) ==
  /\ At(t, "g_swap")
  /\ StartQ(t, [NoLoc EXCEPT !.e = E(t), !.w = W(t)], {<<loc[t].ms, 2, W(t)>>}, "c_take", FALSE)
  /\ UNCHANGED <<workerv, slotv, pg, seen>> /\ UnchangedE
GroupSwap(t) ==
  /\ At(t, "g_swap")
  /\ LET d == loc[t].d2 IN
       /\ loc' = [loc EXCEPT ![t].fi = pg[d].jit[W(t)]]
       /\ pg' = [pg EXCEPT ![d].jit[W(t)] = loc[t].ms + 1]
  /\ Goto(t, "g_bytes")
  /\ UNCHANGED <<workerv, slotv, seen>> /\ UnchangedE
GroupBytes(t) ==
  /\ At(t, "g_bytes")
  /\ pg' = [pg EXCEPT ![loc[t].d2].own[W(t)] = TRUE]
  /\ StartQ(t, loc[t], {<<loc[t].fi, 1, W(t)>>}, "c_bytes", FALSE)
  /\ UNCHANGED <<workerv, slotv, seen>> /\ UnchangedE

CTake(t) ==
  /\ At(t, "c_take")
  /\ IF Takeable(W(t), 1) = {} THEN /\ Refuse(t) /\ Ret(t) /\ UNCHANGED <<used, owner>>
     ELSE /\ Take(t, Min(Takeable(W(t), 1)), 1) /\ Goto(t, "c_load") /\ L(t, 0, Min(Takeable(W(t), 1)), 0) /\ UNCHANGED pg
  /\ UNCHANGED <<workerv, pend, pbits, seen>> /\ UnchangedE
\* compile_page before slots_take, under mu (memory.rs, fill_whole and holds): the table no longer holds the page d. A page once out of
\* the table does not come back, so a step here stands for a fill_whole that found it gone earlier; one that found it held goes on to take.
Gone(t, d) == mu[E(t)] = NoT /\ tbl[E(t)][pg[d].g] # d
CGone(t) ==
  /\ At(t, "c_take") /\ Gone(t, D(t)) /\ Refuse(t) /\ Ret(t)
  /\ UNCHANGED <<workerv, slotv>> /\ Probe("c_gone") /\ UnchangedE
\* armu_jit_load of the page's own code, made from the page's words for its engine's header.
CLoad(t) ==
  /\ At(t, "c_load")
  /\ LET s == loc[t].s IN
       \/ /\ tab[t][s] = Empty
          /\ tab' = [tab EXCEPT ![t][s] = IF M("load_empty") THEN Empty ELSE OwnCode(D(t))] /\ Goto(t, "c_bytes")
       \/ /\ tab[t][s] # Empty \/ HostRefuses
          /\ Goto(t, "c_give") /\ UNCHANGED tab
  /\ UNCHANGED <<numbers, next, num, slotv, pg, loc, seen>> /\ UnchangedE
CGive(t) ==
  /\ At(t, "c_give")
  /\ Give(loc[t].s, 1) /\ Refuse(t) /\ Ret(t)
  /\ UNCHANGED <<workerv, owner, pend, pbits>> /\ Probe("c_give") /\ UnchangedE
CBytes(t) ==
  /\ At(t, "c_bytes")
  /\ pg' = [pg EXCEPT ![D(t)].own[W(t)] = ~M("forget_charge")] /\ Goto(t, "c_store")
  /\ UNCHANGED <<workerv, slotv, loc, seen>> /\ UnchangedE
CStore(t) ==
  /\ At(t, "c_store")
  /\ pg' = [pg EXCEPT ![D(t)].jit[W(t)] = loc[t].s] /\ L(t, loc[t].s, 0, 0) /\ Goto(t, "e_call")
  /\ UNCHANGED <<workerv, slotv, seen>> /\ UnchangedE

EStore(t) ==
  /\ At(t, "e_store")
  /\ pg' = [pg EXCEPT ![D(t)].jit[W(t)] = loc[t].idx] /\ Goto(t, "e_call")
  /\ UNCHANGED <<workerv, slotv, loc, seen>> /\ UnchangedE

\* jit_call through the worker's own table: the code there must be that of the page's words, for its engine's header. d2: the page the
\* code runs in.
ECall(t) ==
  /\ At(t, "e_call")
  /\ LET c == tab[t][loc[t].idx] IN
       /\ viol' = viol \cup CallViol(c, D(t))
       /\ lastc' = IF Track THEN [lastc EXCEPT ![t] = c.k] ELSE lastc
  /\ IF Links \/ MaxRedo > 0 THEN /\ Goto(t, "in") /\ loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.e = loc[t].e, !.w = loc[t].w, !.d2 = D(t)]]
     ELSE Ret(t)   \* without links and redo, the return is all that follows, and touches nothing shared
  /\ UNCHANGED <<workerv, slotv, pg, rec, eng, words, tbl, runE, attn, cur, mu, cnt, ran, seen, relE, runC>>

\* Compiled code returns to the run loop.
ERet(t) ==
  /\ At(t, "in") /\ Ret(t)
  /\ UNCHANGED <<workerv, slotv, pg, seen>> /\ UnchangedE
\* A link to the page d of the slot of the direct region: must_stop, then the worker's slot of d (jit_off), not 0 or u32::MAX.
ELink(t, d) ==
  /\ At(t, "in") /\ Links /\ d \in InTbl(E(t)) \ {loc[t].d2} /\ C(t) \notin attn[E(t)] /\ pg[d].jit[W(t)] \in Slots
  /\ Goto(t, "l_call") /\ loc' = [loc EXCEPT ![t].idx = pg[d].jit[W(t)], ![t].d2 = d]
  /\ UNCHANGED <<workerv, slotv, pg, seen>> /\ UnchangedE
\* The tail call of the link through the own table.
LCall(t) ==
  /\ At(t, "l_call")
  /\ viol' = viol \cup CallViol(tab[t][loc[t].idx], loc[t].d2)
  /\ Goto(t, "in") /\ loc' = [loc EXCEPT ![t].idx = 0] /\ Probe("link_call")
  /\ UNCHANGED <<workerv, slotv, pg, rec, eng, words, tbl, runE, attn, cur, mu, cnt, ran, lastc, relE, runC>>

\* LINK pins the callee in loc[t].d2 (ctx.page). A miss can rebuild only that identity while the mapping still holds it.
\* Per-worker miss batches and cooldowns are abstracted by the choice to return without rebuilding (A4).
EMiss(t) ==
  /\ At(t, "in") /\ cnt.rd < MaxRedo
  /\ LET d == loc[t].d2 IN
     /\ cnt' = [cnt EXCEPT !.rd = @ + 1]
     /\ \/ /\ eng[E(t)].comp /\ d \in InTbl(E(t))
           /\ Goto(t, "x_take") /\ loc' = [loc EXCEPT ![t].ob = pg[d].own[W(t)]]
        \/ Ret(t)
  /\ UNCHANGED <<workerv, slotv, pg, rec, eng, words, tbl, runE, attn, cur, mu, ghostv>>
XTake(t) ==
  /\ At(t, "x_take")
  /\ IF Takeable(W(t), 1) = {} THEN /\ Ret(t) /\ UNCHANGED <<used, owner>>
     ELSE /\ Take(t, Min(Takeable(W(t), 1)), 1) /\ Goto(t, "x_load") /\ loc' = [loc EXCEPT ![t].s = Min(Takeable(W(t), 1))]
  /\ UNCHANGED <<workerv, pend, pbits, pg, seen>> /\ UnchangedE
\* The same in redo, which then stores nothing.
XGone(t) ==
  /\ At(t, "x_take") /\ Gone(t, loc[t].d2) /\ Ret(t)
  /\ UNCHANGED <<workerv, slotv, pg>> /\ Probe("x_gone") /\ UnchangedE
XLoad(t) ==
  /\ At(t, "x_load")
  /\ LET s == loc[t].s IN
       \/ /\ tab[t][s] = Empty
          /\ tab' = [tab EXCEPT ![t][s] = OwnCode(loc[t].d2)] /\ Goto(t, "x_swap")
       \/ /\ tab[t][s] # Empty \/ HostRefuses
          /\ Goto(t, "x_give") /\ UNCHANGED tab
  /\ UNCHANGED <<numbers, next, num, slotv, pg, loc, seen>> /\ UnchangedE
XGive(t) ==
  /\ At(t, "x_give")
  /\ Give(loc[t].s, 1) /\ Ret(t)
  /\ UNCHANGED <<workerv, owner, pend, pbits, pg, seen>> /\ UnchangedE
\* slot.swap(n): fi is the old slot.
XSwap(t) ==
  /\ At(t, "x_swap")
  /\ pg' = [pg EXCEPT ![loc[t].d2].jit[W(t)] = loc[t].s] /\ Goto(t, "x_bytes") /\ loc' = [loc EXCEPT ![t].fi = pg[loc[t].d2].jit[W(t)]]
  /\ UNCHANGED <<workerv, slotv, seen>> /\ UnchangedE
\* jit_bytes.store, then the release of the old own slot (old bytes not 0, old slot not 0 or u32::MAX).
XBytes(t) ==
  /\ At(t, "x_bytes")
  /\ pg' = [pg EXCEPT ![loc[t].d2].own[W(t)] = TRUE]
  /\ LET Q == IF loc[t].ob /\ loc[t].fi \in Slots THEN {<<loc[t].fi, 1, W(t)>>} ELSE {} IN
       /\ StartQ(t, loc[t], Q, "run", FALSE)
       /\ IF Q # {} THEN Probe("redo_release") ELSE UNCHANGED seen
  /\ UNCHANGED <<workerv, slotv>> /\ UnchangedE

----------------------------------------------------------------------------
\* quiet (control.rs) for the call k of thread t on e, with mu: ARMU_ERR_BUSY while a cpu of e runs; else mu stays held, collect,
\* the hold of every cpu of e (q_hold), and the sweep of the pages left. With quiet_race, the code before the hold: the sweep follows the
\* collect.
Sweep(l) == IF l.sp = {} THEN "q_raise" ELSE "q_fs"
Quiet1(t, e, k) ==
  IF Running(e) # {} THEN /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc] /\ UNCHANGED <<pg, mu>>
  ELSE LET F == Fr(e, pg) Q == OwnRel(F) P == Live(e) \ F
           l == [NoLoc EXCEPT !.e = e, !.k = k, !.sp = P, !.sn = Nums, !.ws = IF M("quiet_race") THEN {} ELSE eng[e].cpus]
       IN /\ pg' = Freed(pg, F) /\ mu' = [mu EXCEPT ![e] = t]
          /\ StartQ(t, l, Q, IF M("quiet_race") \/ l.ws = {} THEN Sweep(l) ELSE "q_hold", FALSE)

\* MuGuard::hold (engine.rs, sync.rs hold) under mu, for one cpu u of ws, in any order: its running flag from 0 to 1 by a
\* compare-exchange. A cpu that runs fails it: the flags raised go down (one step: a run that starts on one of them before the others go
\* down only waits for mu), mu goes, and the call returns ARMU_ERR_BUSY. A cpu held refuses a run (StartRun) until q_end.
QHoldU(t, u) ==
  /\ At(t, "q_hold") /\ u \in loc[t].ws
  /\ LET e == E(t)  ws1 == loc[t].ws \ {u} IN
       IF u \in RunC(e)
         THEN /\ eng' = [eng EXCEPT ![e].held = {}] /\ mu' = [mu EXCEPT ![e] = NoT]
              /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc] /\ Probe("hold_busy")
         ELSE /\ eng' = [eng EXCEPT ![e].held = @ \cup {u}] /\ UNCHANGED <<mu, seen>>
              /\ loc' = [loc EXCEPT ![t].ws = ws1] /\ Goto(t, IF ws1 = {} THEN Sweep(loc[t]) ELSE "q_hold")
  /\ UNCHANGED <<workerv, rec, slotv, words, pg, tbl, runE, attn, cur, cnt, ran, lastc, viol, relE, runC>>
QHold(t) == \E u \in loc[t].ws : QHoldU(t, u)

\* A worker can join an equal index until it has an instance of its own. The index identifies page
\* words and function numbers. Two recordings of those words may dispatch different entry points.
JoinInstall(e, n) == eng[e].idx = eng[e].hdr /\ (IF n = NoN THEN TRUE ELSE eng[e].mod[n] = 0)

Call(t, e, k) ==
  /\ Idle(t) /\ eng[e].alive /\ cnt.cl < MaxCalls /\ k \in Calls /\ mu[e] = NoT
  /\ cnt' = [cnt EXCEPT !.cl = @ + 1]
  /\ IF k = "install"
       THEN LET a == Ask(t, FALSE)  n == a.n IN
            /\ IF eng[e].idx = eng[e].hdr
                 THEN /\ numbers' = a.numbers /\ num' = a.num /\ next' = a.next /\ tab' = a.tab
                 ELSE UNCHANGED workerv
            /\ IF JoinInstall(e, n)
                 THEN /\ pg' = IF n = NoN \/ M("no_look_again") THEN pg
                               ELSE [d \in Decoded |-> IF pg[d].e # e \/ pg[d].st = "free" THEN pg[d]
                                                       ELSE [pg[d] EXCEPT !.looked = @ \ {n}, !.jit[n] = IF @ = MAX THEN 0 ELSE @]]
                      /\ rec' = [rec EXCEPT ![t][e] = RecOf(e)]
                      /\ IF n # NoN /\ \E d \in Live(e) : pg[d].jit[n] = MAX THEN Probe("look_again") ELSE UNCHANGED seen
                      /\ UNCHANGED <<pc, loc, mu>>
                 ELSE /\ Goto(t, "q_check") /\ loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.e = e, !.k = k]]
                      /\ UNCHANGED <<pg, rec, seen, mu>>
       ELSE /\ Quiet1(t, e, k) /\ UNCHANGED <<workerv, rec, seen>>
  /\ UNCHANGED <<slotv, eng, words, tbl, runE, attn, cur, ran, lastc, viol, relE, runC>>

QCheck(t) ==
  /\ At(t, "q_check") /\ mu[E(t)] = NoT /\ Quiet1(t, E(t), loc[t].k)
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, cnt, ghostv>>

\* Every cpu of the engine is held during the sweep, so no other thread reads or writes the page's words of compiled code: the forget of
\* every worker of the page and the store of the looked bits are one step, the releases follow. With quiet_race, the steps of the code.
QPageD(t, d) ==
  /\ At(t, "q_fs") /\ ~M("quiet_race") /\ d \in loc[t].sp
  /\ LET sp1 == loc[t].sp \ {d} IN
       /\ pg' = [pg EXCEPT ![d].jit = [n \in Nums |-> 0], ![d].own = [n \in Nums |-> FALSE], ![d].looked = {}]
       /\ StartQ(t, [loc[t] EXCEPT !.sp = sp1], OwnRel({d}), IF sp1 = {} THEN "q_raise" ELSE "q_fs", FALSE)
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, mu, cnt, ghostv>>
QPage(t) == \E d \in loc[t].sp : QPageD(t, d)
\* forget (control.rs) of the page Min(sp) for the worker Min(sn): slot.swap(0).
QFs(t) ==
  /\ At(t, "q_fs") /\ M("quiet_race")
  /\ LET d == Min(loc[t].sp)  n == Min(loc[t].sn) IN
       /\ pg' = [pg EXCEPT ![d].jit[n] = 0] /\ loc' = [loc EXCEPT ![t].fi = pg[d].jit[n]] /\ Goto(t, "q_fb")
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, mu, cnt, ghostv>>
\* jit_bytes.swap(0), and the release when both were set.
QFb(t) ==
  /\ At(t, "q_fb")
  /\ LET d == Min(loc[t].sp)  n == Min(loc[t].sn)  sn1 == loc[t].sn \ {n}
         Q == IF pg[d].own[n] /\ loc[t].fi \in Slots THEN {<<loc[t].fi, 1, n>>} ELSE {}
     IN /\ pg' = [pg EXCEPT ![d].own[n] = FALSE]
        /\ StartQ(t, [loc[t] EXCEPT !.sn = sn1, !.fi = 0], Q, IF sn1 = {} THEN "q_fl" ELSE "q_fs", FALSE)
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, mu, cnt, ghostv>>
\* jit_looked.store(0), then the next page.
QFl(t) ==
  /\ At(t, "q_fl")
  /\ LET d == Min(loc[t].sp)  sp1 == loc[t].sp \ {d} IN
       /\ pg' = [pg EXCEPT ![d].looked = {}]
       /\ Goto(t, IF sp1 = {} THEN "q_raise" ELSE "q_fs") /\ loc' = [loc EXCEPT ![t].sp = sp1, ![t].sn = Nums]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, attn, cur, mu, cnt, ghostv>>
QRaise(t) ==
  /\ At(t, "q_raise")
  /\ attn' = [attn EXCEPT ![E(t)] = eng[E(t)].cpus] /\ Goto(t, IF loc[t].k \in {"install", "clear"} THEN "q_drop" ELSE "q_end")
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, runE, cur, loc, mu, cnt, ghostv>>
\* drop_modules: each worker's instance released, its slot 0.
QDrop(t) ==
  /\ At(t, "q_drop")
  /\ eng' = [eng EXCEPT ![E(t)].mod = [n \in Nums |-> 0]]
  /\ StartQ(t, loc[t], ModRel(E(t)), "q_end", FALSE)
  /\ UNCHANGED <<workerv, rec, slotv, words, pg, tbl, runE, attn, cur, mu, cnt, ghostv>>
\* The new index or setting, the end of the hold of the cpus (Drop for Held) and of mu; the record of armu_aot_install_modules.
QEnd(t) ==
  /\ At(t, "q_end")
  /\ LET e == E(t)  k == loc[t].k IN
       /\ eng' = [eng EXCEPT ![e].idx = CASE k = "install" -> eng[e].hdr [] k = "clear" -> NoB [] OTHER -> eng[e].idx,
                             ![e].comp = CASE k = "enable" -> TRUE [] k = "disable" -> FALSE [] OTHER -> eng[e].comp,
                             ![e].held = {}]
       /\ rec' = [rec EXCEPT ![t][e] = CASE k = "install" -> RecOf(e) [] k = "clear" -> NoRec [] OTHER -> rec[t][e]]
       /\ mu' = [mu EXCEPT ![e] = NoT]
  /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc]
  /\ UNCHANGED <<workerv, slotv, words, pg, tbl, runE, attn, cur, cnt, ghostv>>

\* A thread in armu_jit_worker_end between its first g_eng and g_zero, which holds the lock of the list of engines (engine.rs, ENGINES).
Ending(u) == loc[u].k = "end"

\* armu_jit_worker_end (control.rs, worker_end; engine/slots.rs, give_back): Worker::known, then each engine of the list.
WorkerEnd(t) ==
  /\ Idle(t) /\ "end" \in Calls /\ cnt.cl < MaxCalls /\ num[t] # NoN
  /\ cnt' = [cnt EXCEPT !.cl = @ + 1]
  /\ LET a == Ask(t, FALSE) IN
       /\ numbers' = a.numbers /\ num' = a.num /\ next' = a.next /\ tab' = a.tab
       /\ IF a.n = NoN THEN UNCHANGED <<pc, loc>>
          ELSE /\ Goto(t, "g_eng") /\ loc' = [loc EXCEPT ![t] = [NoLoc EXCEPT !.w = a.n, !.k = "end", !.ws = Engines]]
  /\ UNCHANGED <<rec, slotv, eng, words, pg, tbl, runE, attn, cur, mu, ghostv>>
\* forget_worker (control.rs) on the engine e, under mu: every page of e (live and retired, each_page) forgets the slot and the bytes of the
\* number and its look; the instances of its modules go; the own slots and the instances are released in the thread's own table (they are its
\* number's), mu held across the releases. A freed engine is not in the list. Nothing when the pair no longer holds the thread's token (Worker::known
\* under mu): a Restore beside the end forgot the cells, and a thread that took the number since may be compiling into them.
GEngE(t, e) ==
  /\ At(t, "g_eng") /\ e \in loc[t].ws /\ mu[e] = NoT
  /\ LET n == W(t)  ws1 == loc[t].ws \ {e}  P == Live(e)
         go == eng[e].alive /\ (numbers[n] = t \/ M("end_sweeps_any")) /\ ~M("end_keeps_cells")
         Q == IF go THEN {r \in OwnRel(P) : r[3] = n} \cup (IF eng[e].mod[n] # 0 THEN {<<eng[e].mod[n], ModCount, n>>} ELSE {}) ELSE {}
     IN /\ pg' = IF go THEN [d \in Decoded |-> IF d \in P THEN [pg[d] EXCEPT !.jit[n] = 0, !.own[n] = FALSE, !.looked = @ \ {n}] ELSE pg[d]]
                 ELSE pg
        /\ eng' = IF go THEN [eng EXCEPT ![e].mod[n] = 0] ELSE eng
        /\ StartQ(t, [loc[t] EXCEPT !.e = e, !.ws = ws1], Q, IF ws1 = {} THEN "g_zero" ELSE "g_eng", TRUE) /\ LockIf(e, t, Q, TRUE)
  /\ UNCHANGED <<workerv, rec, slotv, words, tbl, runE, attn, cur, cnt, ghostv>>
GEng(t) == \E e \in loc[t].ws : GEngE(t, e)
\* give_back: the pair zeroed under SLOTS.lock if it still holds the thread's token, which a Restore beside the end gives to no one, and a
\* thread of the restored instance may then hold; the slots pending for the number stay pending. The thread ends: its table and its records
\* go with its JavaScript worker, and it stands for a worker that starts later, without a number.
GZero(t) ==
  /\ At(t, "g_zero")
  /\ numbers' = IF numbers[W(t)] = t \/ M("end_zeroes_any") THEN [numbers EXCEPT ![W(t)] = NoT] ELSE numbers
  /\ num' = [num EXCEPT ![t] = NoN]
  /\ tab' = [tab EXCEPT ![t] = [s \in Slots |-> Empty]] /\ rec' = [rec EXCEPT ![t] = [e \in Engines |-> NoRec]]
  /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc] /\ Probe("given_back")
  /\ UNCHANGED <<next, slotv, eng, words, pg, tbl, runE, attn, cur, mu, cnt, ran, lastc, viol, relE, runC>>

\* armu_engine_free (engine.rs): every page with its own slots, then the modules' instances; nothing else uses the engine (A2).
EngineFree(t, e) ==
  /\ Idle(t) /\ eng[e].alive /\ mu[e] = NoT /\ Running(e) = {} /\ \A u \in Threads : ~Busy(u, e) /\ ~Ending(u)
  /\ pg' = [d \in Decoded |-> IF pg[d].e = e THEN FreePage ELSE pg[d]]
  /\ tbl' = [tbl EXCEPT ![e] = [g \in Pages |-> NoD]] /\ cur' = [c \in Cpus |-> [cur[c] EXCEPT ![e] = NoD]] /\ attn' = [attn EXCEPT ![e] = {}]
  /\ eng' = [eng EXCEPT ![e].alive = FALSE, ![e].idx = NoB, ![e].mod = [n \in Nums |-> 0]]
  /\ StartQ(t, [NoLoc EXCEPT !.e = e], OwnRel(Live(e)) \cup ModRel(e), "ef_end", FALSE)
  /\ UNCHANGED <<workerv, rec, slotv, words, runE, mu, cnt, ghostv>>
EfEnd(t) ==
  /\ At(t, "ef_end") /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, runE, attn, cur, mu, cnt, ghostv>>

\* armu_engine_new at the address e of a freed engine, with the header h and a serial no engine had (jit/stats.rs, SERIALS).
EngineNew(t, e, h) ==
  /\ Idle(t) /\ ~eng[e].alive /\ cnt.en < MaxNew /\ \A u \in Threads : ~Busy(u, e) /\ ~Ending(u)
  /\ eng' = [eng EXCEPT ![e] = NewEng(h, cnt.en + 1)] /\ cnt' = [cnt EXCEPT !.en = @ + 1]
  /\ words' = [words EXCEPT ![e] = [g \in Pages |-> 0]]
  /\ UNCHANGED <<workerv, rec, slotv, pg, tbl, runE, attn, cur, pc, loc, mu, ghostv>>

\* An unmap or protect of the page of code g of e by an idle thread (memory.rs, publish), or a write of the host over it (armu_mem_write,
\* code_invalidate): the page goes, every cpu is told, collect; then quiesce for an unmap or protect (wait), not for the write.
HostRetire(t, e, g) ==
  /\ Idle(t) /\ eng[e].alive /\ mu[e] = NoT /\ tbl[e][g] # NoD /\ cnt.st < MaxStores /\ words[e][g] < MaxVer
  /\ words' = [words EXCEPT ![e][g] = @ + 1] /\ cnt' = [cnt EXCEPT !.st = @ + 1]
  /\ tbl' = [tbl EXCEPT ![e][g] = NoD] /\ attn' = [attn EXCEPT ![e] = eng[e].cpus]
  /\ LET pg1 == [pg EXCEPT ![tbl[e][g]] = Retired(tbl[e][g])]
         F == Fr(e, pg1)  Q == OwnRel(F)
     IN /\ pg' = Freed(pg1, F)
        /\ \E wait \in BOOLEAN :
             StartQ(t, [NoLoc EXCEPT !.e = e, !.ws = RunC(e)], Q, IF wait THEN "u_wait" ELSE "idle", TRUE) /\ LockIf(e, t, Q, TRUE)
  /\ UNCHANGED <<workerv, rec, slotv, eng, runE, cur, ghostv>>
\* A change of the layout that retires no page of code (a map, a protect that removes no right to execute, memory.rs publish with no page
\* dropped) and tells every cpu all the same, with the collect of publish; then quiesce, or not.
HostRaise(t, e) ==
  /\ Idle(t) /\ eng[e].alive /\ mu[e] = NoT /\ cnt.st < MaxStores
  /\ cnt' = [cnt EXCEPT !.st = @ + 1] /\ attn' = [attn EXCEPT ![e] = eng[e].cpus]
  /\ LET F == Fr(e, pg)  Q == OwnRel(F) IN
     /\ pg' = Freed(pg, F)
     /\ \E wait \in BOOLEAN :
          StartQ(t, [NoLoc EXCEPT !.e = e, !.ws = RunC(e)], Q, IF wait THEN "u_wait" ELSE "idle", TRUE) /\ LockIf(e, t, Q, TRUE)
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, tbl, runE, cur, ghostv>>
UWait(t) ==
  /\ At(t, "u_wait") /\ \A r \in loc[t].ws : r \notin RunC(E(t)) \/ r \notin attn[E(t)]
  /\ Goto(t, "idle") /\ loc' = [loc EXCEPT ![t] = NoLoc]
  /\ UNCHANGED <<workerv, rec, slotv, eng, words, pg, tbl, runE, attn, cur, mu, cnt, ghostv>>

\* armu_jit_after_restore of every engine, armu_jit_forget_slots and armu_jit_slots, with no thread in the core but those in
\* armu_jit_worker_end between two engines, holding no mu (a worker may end at any time; the header says why releases under a mu are left
\* out). The workers' tables, numbers and records are their own and stay.
Restore(t) ==
  /\ Idle(t) /\ \A u \in Threads : Idle(u) \/ At(u, "g_eng") \/ At(u, "g_zero")
  /\ cnt.rs < MaxRestores
  /\ cnt' = [cnt EXCEPT !.rs = @ + 1]
  /\ pg' = [d \in Decoded |-> IF pg[d].st = "live" THEN [pg[d] EXCEPT !.jit = [n \in Nums |-> 0], !.own = [n \in Nums |-> FALSE], !.looked = {}]
                              ELSE FreePage]
  /\ attn' = [e \in Engines |-> IF eng[e].alive THEN eng[e].cpus ELSE {}]
  /\ eng' = [e \in Engines |-> [eng[e] EXCEPT !.mod = [n \in Nums |-> 0]]]
  /\ used' = {} /\ owner' = [s \in Slots |-> 0] /\ pend' = [n \in Nums |-> {}] /\ pbits' = {}
  /\ numbers' = [n \in Nums |-> NoT] /\ next' = 0
  /\ UNCHANGED <<num, tab, rec, words, tbl, runE, cur, pc, loc, mu, ghostv>>

\* cpu_new and cpu_free under mu (AnyCpu only): the new cpu c of e has passed every page retired so far and holds no page; a cpu that is
\* freed does not run.
CpuNew(t, e, c) ==
  /\ AnyCpu /\ Idle(t) /\ eng[e].alive /\ mu[e] = NoT /\ c \notin eng[e].cpus
  /\ eng' = [eng EXCEPT ![e].cpus = @ \cup {c}] /\ attn' = [attn EXCEPT ![e] = @ \ {c}] /\ cur' = [cur EXCEPT ![c][e] = NoD]
  /\ pg' = [d \in Decoded |-> IF pg[d].e = e THEN [pg[d] EXCEPT !.owe = @ \ {c}] ELSE pg[d]]
  /\ UNCHANGED <<workerv, rec, slotv, words, tbl, runE, pc, loc, mu, cnt, ghostv>>
CpuFree(t, e, c) ==
  /\ AnyCpu /\ Idle(t) /\ mu[e] = NoT /\ c \in eng[e].cpus /\ c \notin RunC(e) /\ c \notin eng[e].held
  /\ eng' = [eng EXCEPT ![e].cpus = @ \ {c}]
  /\ UNCHANGED <<workerv, rec, slotv, words, pg, tbl, runE, attn, cur, pc, loc, mu, cnt, ghostv>>

----------------------------------------------------------------------------
RunStep(t) ==
  \/ \E g \in Pages : Fetch(t, g) \/ GuestStore(t, g)
  \/ CheckPoint(t) \/ EndRun(t) \/ EnterStart(t)
EnterStep(t) ==
  \/ ELoad(t) \/ EDrain(t) \/ ELook(t) \/ IFind(t) \/ ICmp(t) \/ ITake(t) \/ ILoad(t) \/ IGive(t) \/ ILoaded(t)
  \/ (GroupPairs /\ ((\E d \in Decoded : GroupTake(t, d)) \/ GroupLoad(t) \/ GroupAbort(t) \/ GroupSwap(t) \/ GroupBytes(t)))
  \/ CCheck(t) \/ CTake(t) \/ CGone(t) \/ CLoad(t) \/ CGive(t) \/ CBytes(t) \/ CStore(t) \/ EStore(t) \/ ECall(t)
  \/ ERet(t) \/ (\E d \in Decoded : ELink(t, d)) \/ LCall(t) \/ EMiss(t) \/ XTake(t) \/ XGone(t) \/ XLoad(t) \/ XGive(t) \/ XSwap(t) \/ XBytes(t)
QuietStep(t) == QCheck(t) \/ QHold(t) \/ QPage(t) \/ QFs(t) \/ QFb(t) \/ QFl(t) \/ QRaise(t) \/ QDrop(t) \/ QEnd(t)
\* The steps of a thread inside a call or a run that it must take (it does not stay inside a call for ever).
Busy1(t) == EnterStep(t) \/ Pass(t) \/ RunEnd(t) \/ QuietStep(t) \/ RelMark(t) \/ RelGive(t) \/ EfEnd(t) \/ UWait(t) \/ GEng(t) \/ GZero(t)
Begin(t) ==
  \/ \E e \in Engines : \/ StartRun(t, e) \/ (\E k \in Calls : Call(t, e, k)) \/ EngineFree(t, e) \/ (\E h \in Headers : EngineNew(t, e, h))
                        \/ (\E g \in Pages : HostRetire(t, e, g)) \/ HostRaise(t, e)
                        \/ (\E c \in Cpus : CpuNew(t, e, c) \/ CpuFree(t, e, c))
  \/ Restore(t) \/ WorkerEnd(t)
Step(t) == Begin(t) \/ RunStep(t) \/ Busy1(t)
\* Every thread idle and nothing left to do: the end of a bounded behaviour, not a deadlock.
Done == (\A u \in Threads : Idle(u)) /\ UNCHANGED vars

Next == (\E t \in Threads : Step(t)) \/ Done
Spec == Init /\ [][Next]_vars
FairSpec == Spec /\ \A t \in Threads : WF_vars(Busy1(t))
\* The runners keep running and entering the page under the cursor: InstallRuns asks what such a runner ends up running.
BusySpec == FairSpec /\ \A t \in Runners : /\ SF_vars(\E e \in Engines : StartRun(t, e)) /\ SF_vars(Fetch(t, 1)) /\ SF_vars(EnterStart(t))


----------------------------------------------------------------------------
NoViolation == viol = {}
CallsFilled == "call_empty" \notin viol
CallsMatch == "call_wrong" \notin viol
ReleasesOwned == "rel_span" \notin viol
Holds(t) == num[t] # NoN /\ (M("counter") \/ numbers[num[t]] = t)
NumbersApart == \A t1, t2 \in Threads : t1 # t2 /\ Holds(t1) /\ Holds(t2) => num[t1] # num[t2]
NumbersOfRunners == \A t \in Threads : num[t] # NoN => t \in ran

LiveAll == {d \in Decoded : pg[d].st # "free"}
\* A thread between slots_take and the store of the slot: the span it took.
Taken(u) ==
  CASE pc[u] \in {"g_load","g_swap"} -> Span(loc[u].ms, 2)
    [] pc[u] = "g_bytes" \/ loc[u].ret = "c_bytes" -> {loc[u].ms}
    [] pc[u] \in {"i_load", "i_give", "i_loaded"} -> Span(loc[u].s, ModCount)
    [] pc[u] \in {"c_load", "c_give", "c_bytes", "c_store", "x_load", "x_give", "x_swap"} -> {loc[u].s}
    [] pc[u] = "x_bytes" /\ pg[loc[u].d2].jit[loc[u].w] = loc[u].s /\ ~pg[loc[u].d2].own[loc[u].w] -> {loc[u].s}
    [] OTHER -> {}
\* A thread that has the slot to release: the redo's old slot, the slot forget swapped out, the spans of its queue.
ToRelease(u) ==
  (IF pc[u] = "g_bytes" THEN {<<loc[u].fi, loc[u].w>>} ELSE {})
  \cup (IF pc[u] = "x_bytes" /\ loc[u].ob /\ loc[u].fi \in Slots THEN {<<loc[u].fi, loc[u].w>>} ELSE {})
  \cup (IF pc[u] = "q_fb" /\ pg[Min(loc[u].sp)].own[Min(loc[u].sn)] /\ loc[u].fi \in Slots THEN {<<loc[u].fi, Min(loc[u].sn)>>} ELSE {})
  \cup {<<s, r[3]>> : <<s, r>> \in {x \in Slots \X loc[u].q : x[1] \in Span(x[2][1], x[2][2])}}
  \cup (IF pc[u] = "rg" THEN {<<s, owner[s]>> : s \in Span(loc[u].s, loc[u].n)} ELSE {})
\* The holders of slot s, each with its number.
Holders(s) ==
  {<<"page", d, n>> : <<d, n>> \in {x \in LiveAll \X Nums : pg[x[1]].own[x[2]] /\ pg[x[1]].jit[x[2]] = s}}
  \cup {<<"mod", e, n>> : <<e, n>> \in {x \in Engines \X Nums : eng[x[1]].mod[x[2]] # 0 /\ s \in Span(eng[x[1]].mod[x[2]], ModCount)}}
  \cup {<<"tmp", u, W(u)>> : u \in {x \in Threads : s \in Taken(x)}}
  \cup {<<"rel", u, n>> : <<u, n>> \in {x \in Threads \X Nums : <<s, x[2]>> \in ToRelease(x[1])}}
SlotsAddUp == \A s \in Slots : /\ Cardinality(Holders(s)) <= 1
                               /\ (s \in used <=> Holders(s) # {})
                               /\ \A h \in Holders(s) : owner[s] = h[3]
\* Between slot.swap and jit_bytes.store of redo the page names the new slot with the old bytes.
Redoing(d, n) == \E u \in Threads : pc[u] = "x_bytes" /\ loc[u].d2 = d /\ loc[u].w = n
GroupFilled == \A t \in Threads : At(t, "g_bytes") =>
  tab[t][loc[t].ms+1] = OwnCode(loc[t].d2)
RefsSound == \A d \in LiveAll, n \in Nums :
  LET s == pg[d].jit[n] IN
  s \in Slots /\ ~Redoing(d, n) => /\ s \in used /\ owner[s] = n
                                  /\ IF pg[d].own[n] THEN Holders(s) = {<<"page", d, n>>}
                                     ELSE LET base == eng[pg[d].e].mod[n] IN
                                          /\ base # 0 /\ s \in Span(base, ModCount) /\ ModPages[s - base + 1] = pg[d].g
TablesMatchMap == \A t \in Threads : Holds(t) =>
  \A s \in Slots : tab[t][s] # Empty => s \in pend[num[t]] \/ (s \in used /\ owner[s] = num[t])
PendingFree == \A n \in Nums : \A s \in pend[n] : ~(s \in used /\ owner[s] = n)

Installed(t, e) == eng[e].alive /\ eng[e].idx # NoB /\ Of(t, e).b = eng[e].idx
InstallRuns == \A t \in Runners, e \in Engines : (<>[](Installed(t, e) /\ words[e][1] = 0)) => []<>(lastc[t] = "mod")

\* The states the probes look for (the events are added to seen by the steps that make them).
ProbeState(tag) ==
  CASE tag = "two_numbers" -> \E t1, t2 \in Threads : t1 # t2 /\ Holds(t1) /\ Holds(t2)
    [] tag = "no_number" -> \E t \in Threads : pc[t] = "run" /\ W(t) = NoN
    [] tag = "pending_taken" -> \E n \in Nums : \E s \in pend[n] : s \in used /\ owner[s] # n
    [] tag = "page_own" -> \E d \in LiveAll, n \in Nums : pg[d].own[n] /\ pg[d].jit[n] \in Slots
    [] tag = "page_mod" -> \E d \in LiveAll, n \in Nums : ~pg[d].own[n] /\ pg[d].jit[n] \in Slots
    [] tag = "table_code" -> \E t \in Threads : Holds(t) /\ \E s \in Slots : tab[t][s] # Empty
    [] tag = "mu_release" -> \E u \in Threads : pc[u] \in {"rq", "rg"} /\ loc[u].unl
    [] tag = "two_live_engines" -> \E e1, e2 \in Engines : e1 # e2 /\ Running(e1) # {} /\ Running(e2) # {}
    [] tag = "installed_mod" -> \E t \in Runners, e \in Engines : Installed(t, e) /\ lastc[t] = "mod"
    [] OTHER -> FALSE
\* A cpu that runs without ATTN_CODE has its cursor at the page of the table, or none.
CurFresh == \A t \in Threads : runE[t] # NoE /\ runC[t] \notin attn[runE[t]] /\ pc[t] # "pass" =>
  cur[runC[t]][runE[t]] \in {NoD} \cup InTbl(runE[t])
NotProbed == ~(ProbeTag \in seen \/ ProbeState(ProbeTag))

RunnerSymmetry == Permutations(Runners)
=============================================================================
