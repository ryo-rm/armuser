------------------------------ MODULE CoreMap ------------------------------
(* The concurrency contract of the core for the address space, the decoded code and the stop request (include/armuser/cpu.h, mem.h):
   several cpus of one engine run in their own host threads while other threads change the page map, invalidate code and request stops.

   Configurations select from the following invariants. PageIn models individual
   frame pointers. CorePiece separately checks publication of a fixed piece.
   Host edits and growth serialize on op. Invalidation may overlap either.
   A failed attempt to take op has no step.
   NoViolation   the set viol stays empty. A step adds
     decode_freed, read_freed, write_freed, peek_freed   a cpu touches host memory of a mapping after the change that removed it has swept
                     (armu_mem_unmap, a replacing armu_mem_map: "the caller may free the host memory when the call returns");
     exec_old_mapping  a cpu executes an instruction decoded from such a mapping;
     read_revoked, write_revoked, exec_revoked   a cpu uses a permission after the armu_mem_protect that removed it has returned; exec_revoked also:
                     a cpu executes an instruction of a page of the direct region after the armu_mem_region_set_exec that made it not executable has returned;
     exec_stale    a cpu executes an instruction decoded from bytes older than a guest write to a page-map page, an ic ivau, a armu_mem_write or a
                     armu_code_invalidate that had returned before the cpu's last check point began (mem.h: visible "to other cpus at their next check
                     point"; a new run counts as one, and so does the cpu's own ic ivau);
     watch_mismatch  a run calls a watch function with the user pointer of another armu_mem_set_hook;
     watch_unseen    a run with a watch makes an access to the page map through a page the cpu remembers, which the watch is not told of;
     read_unfilled, decode_unfilled   a cpu reads, writes or decodes a frame of the frame region before the embedder has written its bytes
                     (armu_mem_map_frames: a cpu finds the frame "never before the bytes"); read_freed also: a cpu reaches a frame that the
                     embedder has taken away; exec_stale also: a cpu executes an instruction decoded from a frame that was taken away before
                     the run began.
   LayoutLive    no thread holds a layout that the sweep has freed.
   SlotsLive     no cpu holds a layout whose slot table has been freed.
   PageLive      no cpu holds a cursor into a decoded page that has been freed: no cpu reads a freed page.
   TableSound    a decoded page of the page map belongs to the mapping the current layout has at that page.
   SlotSound     a slot of the direct region holds a decoded page only while the current layout makes its page executable: fetch_near and fetch_page rely on it.
   StopNotLost   a stop request that has returned stays pending until a run of that cpu returns ARMU_YIELD_STOP_REQUEST.
   StopBounded   a cpu executes no instruction after the first check point that begins after the request returned.
   Deadlock freedom is TLC's own check. Termination of every engine call and of a stopped run (CoreMapLive*.cfg) is checked under the fairness below,
   and so is PagesFreed: a decoded page that left the table is freed, when every cpu keeps reaching check points or ends its run.

   The steps follow crates/core/src: every action names the function it models. A critical section of RawEngine::mu or RawEngine::op is one step unless
   it reads or writes more than one variable that other threads access without the lock; then each such access is a step.

   Assumptions, all of them:
   A1 Interleaving semantics: every step is atomic and sequentially consistent. Weak memory orderings are outside the model; the three store-then-load
      pairs it relies on are written with SeqCst and a fence in the code (running / layout in armu_cpu_run and quiesce, nlive / guest bytes in
      fetch_slow and invalidate_pages, running / attn in Pin::new and in raise_attn with the collection that follows it).
   A2 The embedder keeps the contract: one thread per cpu at a time; the watch callback only reads memory and requests stops, and returns;
      host memory given to armu_mem_map stays valid until the removing call returns; no cpu is created or freed while others run; exit
      addresses and the hostcall region are not changed during the runs.
   A3 Each change covers one page. Multi-page ranges and intermediate states within one locked drop are outside the model.
   A4 A run is a run without ARMU_RUN_EXACT. An exact run has a check point before every instruction, which the guest of this model can reproduce
      with a taken branch after every instruction; the budget is an event like any other.
   A5 Guest programs are arbitrary: any instruction at any time, at most Straight instructions between two check points (1024 in the code:
      a page of straight-line code).
   A6 Fairness, for the liveness properties only: a thread that is inside a call and can take a step infinitely often takes one (strong
      fairness: the spin lock of state.rs gives no fairness of its own). No fairness for starting a run: a cpu may stay outside armu_cpu_run
      for ever, which is a cpu blocked in a host call.
   A7 The epochs of engine.rs (Shared::epoch, CpuShared::passed, the stamp of a retired page) are modelled by their order alone: owe[i] is the
      set of cpus whose `passed` is below the stamp of the retired page i; a cpu that stores the epoch in `passed` leaves every set. There are
      NP + 1 decoded pages to allocate; with none free a fetch fails, as with an allocator without memory. The pages are numbered in the
      order they were allocated, and renumbered when one is freed; a cursor into a freed page gets -1.
   A8 Reclaim = FALSE leaves the decoded pages out: none is numbered, retired or freed, no thread collects, and a check point has no pass. The configurations of the
      properties that do not speak of freed pages use it, to stay small. What they prove holds for the code: the steps of a collection change
      nothing but pst, owe, tabs, the numbers of the pages and the holder of mu, and the steps other threads take during one need no lock, so a
      behaviour with the collections left out is a behaviour of that model. The liveness properties are checked with Reclaim = TRUE.
   A9 A armu_mem_map_direct that grows the region (Calls has "grow") gives the layout a new slot table and retires the old one; the pages of
      the model stay as they are, because the decoded pages move from the old slots to the new ones under mu. A table is named by the
      generation of the layout that brought it; its epochs are modelled as those of a page (A7). The first armu_mem_map_direct, which has no
      table to retire, is made before the runs.
   A10 The executable ranges of a direct region made without ARMU_PROT_X (Layout::exec) are modelled per page: "x" in the layout's entry of a
      page of the direct region says that the page lies in a range. Every page starts in one. Without "exec" in Calls this is also a region
      made with ARMU_PROT_X, where armu_mem_region_set_exec is refused.
   A11 A decoded page is filled where it is executed (memory.rs, fill; engine.rs, Pages::put): a record of it is empty until a cpu runs into
      it and decodes, under mu, the straight line from there. The model keeps a decoded page as one unit with one version, the version of
      the bytes when the page entered the table: a record filled later is decoded from the bytes of that moment, which are no older, so a
      page that is not stale by its version has no stale record. Which records are filled is not modelled: at any instruction a cpu may
      find the record under its cursor empty (Empty), and a cpu that finds a page in a slot may find the record of its pc empty there
      (FSlot); both take the cpu through a check point to page_install or fetch_slow, where the fill reads the bytes of the page under mu
      from the current layout (FInst, FSlow). A record is written by the holder of mu only and published by one atomic store, so a
      reader sees an empty record or a whole instruction: the model has no step inside a record.
      An engine keeps the records of a page whole, behind the page's header, or in chunks that the fill allocates (engine.rs, Geo;
      Pages::rec, Pages::new_chunk). A chunk the page lacks is records that are empty, it enters the table of the page under mu
      with one atomic store as a record does, and its memory goes back to its slab with the page and never before (free_page), so
      it is no unit of its own here: two cpus that need the same chunk are two fills, one after the other, and a cpu that holds a
      chunk holds its page (th[c].cur). The cursor of run_loop is a chunk and the page it is a chunk of (engine.rs, Cursor::page), and a
      check point takes both (Pin::checkpoint, which borrows the Cursor exclusively); where pc leaves the chunk for another chunk of that page which has the record of
      pc, the cursor moves there with a load of the page's table (run.rs, next_chunk), a retired page's too: the cpu stays in the
      page and holds what it held, which is Exec with p = th[c].pg. A fill that finds the page but no memory for the chunk of pc
      faults as a fetch without memory for the page does (FInst, FSlow: the branches under ~HasFree, which is the allocator
      without memory; they exist where pages are reclaimed, Reclaim, as the fetch without memory for a page does).
   A12 A frame region (Calls has "frames": the pages of DirectPages are the pages of a region made by armu_mem_map_frames, before the runs)
      has its memory page by page, in a table the embedder owns and writes without a call of the engine (vmem.rs, Frames). frm is the table
      and the frame behind it: "none" (the pointer is NULL), "bytes" (the embedder has a frame with its bytes, the pointer is NULL), "ready"
      (the pointer names it), and "word" (the pointer names a frame that has no bytes yet, which only the mutation reaches). The embedder
      gives a page its frame at any time (PageIn: two steps of its own, in the order the header states) and takes it away while no cpu is
      inside armu_cpu_run, with armu_code_invalidate before the next run (Evict, with "evict" in Calls; the bytes the page gets next are
      other bytes: ver). The model does not say which thread gives a frame: the cpu's own between two runs, or another while cpus run.
      A cpu loads the pointer and uses the frame in two steps (FAcc1, FAcc2: FrameView::at and the host access behind it), and decodes a
      page from its frame under mu (FInst: page_install, region_page); a pointer that is NULL ends the run with ARMU_EV_NO_FRAME.
      The clean bit of a table made with ARMU_FRAMES_CLEAN_BIT is not modelled: a cpu that clears it before a store (Frames::frame_to_write)
      changes the pointer to the same frame, which is "ready" before and after, and the embedder sets it only with the frame or while no
      cpu runs (its harnesses in vmem.rs check the access through a pointer that has the bit).
   Bounds: the constants below. MaxOps, MaxWrites, MaxRuns and MaxStops bound the number of calls, guest writes, runs and requests;
   Calls names the engine calls other threads make in a configuration (map, unmap, protect, invalidate, write = armu_mem_write,
   grow = armu_mem_map_direct with a larger size, exec = armu_mem_region_set_exec, both ways, frames = the region is a frame region and its
   pages get frames, evict = frames are taken away, hold = armu_cpu_clear_exclusive, armu_sysreg_read, armu_sysreg_write or armu_event_text
   on a cpu, which hold its running flag for the call).

   Mut changes the model or the embedder assumptions. The eviction and
   pointer-before-bytes cases deliberately violate the embedder contract.
   drop_stop loses the saved attention word on return from collection.
   skip_op starts an edit while another host holds op. skip_scan collects
   without checking running cpus. retire_in_place leaves a retired page in
   the table where a second caller could find and retire it again.
   ignore_running misses a pinned run in quiesce. free_current excludes
   the newest layout from the backing block lifetime scan.
   split_drop        edit forgets the decoded pages in a critical section of its own, before it publishes the layout;
   late_nlive        fetch_slow raises nlive after it has read the bytes it decodes;
   early_invalidate  mem_miss forgets the decoded pages before the caller's atomic store, not after it;
   nlive_before_raise  drop_code_pages stores nlive before raise_attn has told the cpus;
   racy_watch        armu_cpu_run copies the watch function and its user pointer without the lock;
   no_raise          publish does not raise attn for a change that waits: a cpu that never has another reason to reload keeps the
                     old layout, and the call never returns (a violation of CallsReturn);
   skip_self         a cpu that retires a page inside an instruction collects too, and does not look at itself, as if it were at a check
                     point: the cpu that invalidates the page it runs in frees it under its own cursor (a violation of PageLive);
   no_end_collect    the end of a run does not collect: a page retired under a cpu whose run then ends without a check point stays
                     retired until something else happens to the engine (a violation of PagesFreed);
   late_pass         a check point loads the layout first and passes the epoch afterwards: a region that grows between the two has its
                     old slot table freed under the cpu that holds the old layout (a violation of SlotsLive);
   split_exec_drop   region_set_exec clears the slots in a critical section of its own, before it publishes the layout: page_install decodes
                     the page again in between, and the slot keeps it after the call has returned;
   exec_test_unlocked  fetch_page tests the executable ranges of the layout it loaded without the lock, and page_install does not test:
                     a cpu that loaded the layout before the removal fills the slot after it;
   keep_near         Mem::checkpoint keeps the pages of the page map the cpu remembers (vmem.rs, Near): a load through one reads the
                     memory of a mapping after the unmap that waited for the check point has swept;
   kept_any_layout   a run takes over the pages the last runs of the cpu remembered whatever layout it loads (Remembered::start): a
                     change that waits finds the cpu running on the new layout, does not wait for it, and frees memory that the
                     cpu still remembers;
   near_unwatched    a run with a watch takes over the pages earlier runs of the cpu remembered (Remembered::start): an access through
                     one is not reported to the watch;
   kept_code_unchecked  a run starts with its cursor in the decoded page the last run of the cpu ended in without looking at the
                     attention word (Pin::new): it executes code that an invalidation dropped while the cpu was outside a run, and
                     reads a page that was freed meanwhile (a violation of PageLive);
   kept_code_any_layout  a run starts with its cursor in that page whatever layout it loads (Pin::new): a protect or an unmap installs
                     its layout before it raises the bit, the cpu enters in between and announces the new generation, the change does
                     not wait for it, and the cpu runs the page it noted before the change (a violation of NoViolation, exec_revoked);
   word_before_bytes  the embedder stores the pointer of a frame before it writes the bytes of the frame: a cpu reads the frame, or
                     decodes it, in between (read_unfilled, decode_unfilled);
   evict_running     the embedder takes a frame away while a cpu runs: the cpu has loaded the pointer and reaches the frame after it is
                     gone (read_freed);
   evict_no_invalidate  the embedder takes a frame away and does not call armu_code_invalidate: the next run executes what was decoded
                     from the frame (exec_stale);
   sweep_unscanned   a change that does not wait (a new map, an added permission) frees the older layouts without the scan of the
                     cpus (sweep_behind): a cpu that runs on the layout it replaced holds a freed layout (a violation of LayoutLive);
   sweep_all_behind  the scan of such a change finds a cpu that runs on an older layout, and the sweep frees the layouts up to and
                     including the one that cpu announced, not only those before it (a violation of LayoutLive).

   A cpu keeps the pages of the page map it remembers from one run to the next (engine.rs, Kept: nr and nw), with the generation of the
   layout under which it remembered them (ng). It is not waited for while it does not run. A run takes the pages over only if the
   layout it loads after it claimed running is that one (SLay): then no layout was published since, so no mapping went, and a change
   published later waits for this cpu as for any running one.

   The page of the cursor lives in the cpu too (engine.rs, KeptCode), so the page the cursor was in when a run ended stays noted (kc,
   with the generation kg of the layout the cpu held), and the next run starts with the cursor in that page, without a fetch and
   without the check point of a miss (SStop). A cpu outside a run holds nothing: the page may be retired and freed, and the note
   may name a freed page (kc.id = -1), which breaks nothing while nobody reads through it. The run starts in the page only if the
   attention word, which it loads after it claimed running, has no ATTN_CODE: whatever retires a page raises the bit for every
   cpu before anything collects, and only a check point of the cpu, which takes the cursor, lowers it. So such a page is one a
   collection still sees the cpu owing, and the code in it is no older than what the run owes at its start (mustVer, SCas). The
   generation is compared too, and it is what keeps a run from executing code whose right to execute was revoked: a protect or an
   unmap installs its layout before it raises the bit, so a cpu that enters in between loads the new layout, announces it in seen,
   and loads the attention word before the raise; the change then does not wait for it (its seen is current), and a protect of the
   page map retires no page, so the bit does not cover it at all. The run must therefore start on the layout its last run ended
   on (kept_code_any_layout). A hostcall region changed between two runs (A2) is the case the model leaves out: it publishes a
   layout, drops the decoded pages of the page map it covers in the same hold of mu and raises the bit, as the publish of an unmap does (E3 with dropc). *)
EXTENDS Integers, FiniteSets, TLC

CONSTANTS Cpus, Hosts, MapPages, DirectPages, None,
          MaxOps, MaxWrites, MaxRuns, MaxStops, Straight, Watch, PairOps, Calls, Mut, Reclaim, Track

Pages == MapPages \cup DirectPages
NP == Cardinality(Pages)
Threads == Cpus \cup Hosts
Perms == {"r", "w", "x"}
Blocks == 1..(NP + MaxOps)          \* one block of host memory per mapping ever made; 0 = not mapped
Blk0 == CHOOSE f \in [Pages -> 1..NP] : \A p, q \in Pages : p # q => f[p] # f[q]
PageIds == 1..(NP + 1)               \* the decoded pages the allocator has; 0 = none
NoDec == [page |-> None, blk |-> 0, ver |-> 0, id |-> 0]
Max(a, b) == IF a > b THEN a ELSE b
M(name) == name \in Mut
ASSUME Mut \subseteq {"retire_in_place", "skip_scan", "drop_stop", "skip_op", "ignore_running", "free_current", "early_invalidate", "evict_no_invalidate", "evict_running", "exec_test_unlocked", "keep_near", "kept_any_layout", "kept_code_any_layout", "kept_code_unchecked", "late_nlive", "late_pass", "near_unwatched", "nlive_before_raise", "no_end_collect", "no_raise", "racy_watch", "skip_self", "split_drop", "split_exec_drop", "stale_attn", "sweep_all_behind", "sweep_unscanned", "word_before_bytes"}

VARIABLES
  mu, op, plock,        \* RawEngine::mu, RawEngine::op, mem_ops::PAIR_LOCK: the holder or None
  gen, lay,             \* Shared::gen (engine.rs) and the layouts by generation; lay[gen] is Shared::cur = RawEngine::layout
  freedL, dead,         \* generations of freed layouts; blocks whose host memory may be gone
  ver,                  \* per block: how many times its bytes were written
  tbl, nlive,           \* decoded pages (Table::code for the page map, Layout::slots for the direct region); RawEngine::nlive
  pst, owe,             \* per decoded page: "free", "live" (in the table) or "ret" (on Shared::retired); the cpus that have not passed its stamp (A7)
  attn, running, seen,  \* CpuShared::attn, CpuShared::running, CpuShared::seen
  ewFn, ewUser,         \* Shared::hook: the function and the user pointer of the MemHook (0 = none)
  th,                   \* the locals of every thread
  bud,                  \* calls, writes, runs and requests made so far
  doneVer, mustVer, revoked, pend, late, viol,  \* ghosts, see the properties
  mk,                   \* ghost of PagesFreed, with Track: one retired page (id; 0 = none), and a bit that flips when the mark moves to another
  tabs,                 \* the slot tables of the direct region (A9): of = the table of each layout, ret = those on Shared::retired, owe as for the pages, freed
  frm                   \* the frame table of a frame region, per page (A12): "none", "bytes", "word" or "ready"

vars == <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, pst, owe, attn, running, seen, ewFn, ewUser, th, bud, doneVer, mustVer, revoked, pend, late, viol, mk, tabs, frm>>

CurL == lay[gen]
InitLayout == [p \in Pages |-> [blk |-> Blk0[p], prot |-> Perms]]
NoNear == [p \in Pages |-> 0]        \* Remembered::rd and Remembered::wr (vmem.rs, Near; kept in the cpu, engine.rs Kept): per page of the page map the block the cpu remembers for it; 0 = none
Locals == [pc |-> "idle", cl |-> 0, ch |-> -1, cur |-> NoDec, pg |-> None, tp |-> None, ca |-> {}, sl |-> 0, k |-> "loop", wr |-> FALSE, nr |-> NoNear, nw |-> NoNear,
           ng |-> 0,         \* Remembered::gen (vmem.rs): the generation of the layout under which nr and nw were last filled; 0 while both are empty, when it decides nothing
           kc |-> NoDec, kg |-> 0,   \* KeptCode (engine.rs) of a cpu outside a run: the decoded page its last run ended in, and the generation of the layout that run held then
           wf |-> 0, wu |-> 0, ri |-> {}, tv |-> 0, tb |-> 0, bl |-> {}, tk |-> {}, k2 |-> "loop", hop |-> [mode |-> "none"]]

Init ==
  /\ mu = None /\ op = None /\ plock = None
  /\ gen = 0 /\ lay = [g \in 0..MaxOps |-> InitLayout] /\ freedL = {} /\ dead = {}
  /\ ver = [b \in Blocks |-> 0]
  /\ tbl = [p \in Pages |-> NoDec] /\ nlive = 0
  /\ pst = [i \in PageIds |-> "free"] /\ owe = [i \in PageIds |-> {}]
  /\ attn = [c \in Cpus |-> {}] /\ running = [c \in Cpus |-> FALSE] /\ seen = [c \in Cpus |-> 0]
  /\ ewFn = (IF Watch THEN 1 ELSE 0) /\ ewUser = (IF Watch THEN 1 ELSE 0)
  /\ th = [t \in Threads |-> Locals]
  /\ bud = [ops |-> 0, writes |-> 0, runs |-> 0, stops |-> 0]
  /\ doneVer = [b \in Blocks |-> 0] /\ mustVer = [c \in Cpus |-> [b \in Blocks |-> 0]]
  /\ revoked = [b \in Blocks |-> {}] /\ pend = [c \in Cpus |-> FALSE] /\ late = [c \in Cpus |-> FALSE] /\ viol = {}
  /\ mk = [id |-> 0, flip |-> FALSE]
  /\ tabs = [of |-> [g \in 0..MaxOps |-> 0], ret |-> {}, owe |-> [i \in 0..MaxOps |-> {}], freed |-> {}]
  /\ frm = [p \in DirectPages |-> IF "frames" \in Calls THEN "none" ELSE "ready"]

At(t, s) == th[t].pc = s
\* The locals of a thread outside a run: what a cpu keeps for its next run stays (engine.rs, Kept), the rest is gone.
Rest(t) == [Locals EXCEPT !.nr = th[t].nr, !.nw = th[t].nw, !.ng = th[t].ng, !.kc = th[t].kc, !.kg = th[t].kg]
\* The locals of a cpu whose running flag has just fallen. keep: the run had a pin, and the page of its cursor stays noted in the cpu
\* (KeptCode: while the cpu runs, the page of cur and the generation of cl; the cpu's own memory, written by no step of its own).
AfterRun(c, keep) == LET r == IF keep THEN [Rest(c) EXCEPT !.kc = th[c].cur, !.kg = th[c].cl] ELSE Rest(c)
                     IN IF Reclaim THEN [r EXCEPT !.pc = "r_end"] ELSE r
Hit(c) == th[c].cur.page = th[c].pg
V(cond, name) == IF cond THEN {name} ELSE {}
\* The cpu executes the instruction under its cursor (run_loop: the dispatch on ins.op).
ExecV(c) == LET d == th[c].cur IN
  V(d.blk \in dead, "exec_old_mapping") \cup V(d.ver < mustVer[c][d.blk], "exec_stale") \cup V("x" \in revoked[d.blk], "exec_revoked")
Watching(c) == th[c].wr /\ th[c].wf # 0
Count(t) == Cardinality({p \in MapPages : t[p] # NoDec})
Pend == {i \in PageIds : pst[i] = "ret"}
NothingRetired == Pend = {} /\ tabs.ret = {}       \* RawEngine::nretired is zero
HasFree == ~Reclaim \/ \E i \in PageIds : pst[i] = "free"
NewId == IF ~Reclaim THEN 0 ELSE CHOOSE i \in PageIds : pst[i] = "free" /\ \A j \in PageIds : pst[j] = "free" => i <= j
Live(i) == IF i = 0 THEN pst ELSE [pst EXCEPT ![i] = "live"]
\* drop_code_pages, or clearing a slot, with Pages::retire of the page that was there: it gets the next epoch as its stamp, which no cpu has passed.
\* RawEngine::nlive, which writers read without the lock, follows only after raise_attn (the last Raise step).
Drop(p) == /\ tbl' = IF M("retire_in_place") THEN tbl ELSE [tbl EXCEPT ![p] = NoDec]
           /\ nlive' = IF M("nlive_before_raise") THEN Count(tbl') ELSE nlive
           /\ IF tbl[p] = NoDec \/ ~Reclaim THEN UNCHANGED <<pst, owe, mk>>
                ELSE /\ pst' = [pst EXCEPT ![tbl[p].id] = "ret"]
                     /\ owe' = [owe EXCEPT ![tbl[p].id] = Cpus]
                     /\ mk' = IF Track /\ mk.id = 0 THEN [mk EXCEPT !.id = tbl[p].id] ELSE mk
Done(b, v) == doneVer' = IF b = 0 THEN doneVer ELSE [doneVer EXCEPT ![b] = Max(@, v)]
Framed == "frames" \in Calls                    \* the region of DirectPages is a frame region (A12)
HasWord(p) == frm[p] \in {"word", "ready"}      \* Frames::frame, FrameView::at (vmem.rs): the pointer of the page is not NULL

----------------------------------------------------------------------------
(* cpu_run (run.rs), the work of armu_cpu_run, up to the loop. *)

\* The checks before the cas on CpuShared::running. Under racy_watch: the test of Shared::hook outside any lock.
StartRun(c, w, p) ==
  /\ At(c, "idle") /\ bud.runs < MaxRuns
  /\ \A h \in Hosts : th[h].hop.mode # "evict"   \* mem.h: the armu_code_invalidate of a frame that was taken away comes before the next run
  /\ bud' = [bud EXCEPT !.runs = @ + 1]
  /\ th' = [th EXCEPT ![c] = IF w /\ M("racy_watch") /\ ewFn = 0 THEN Rest(c) ELSE [Rest(c) EXCEPT !.pc = "s_cas", !.wr = w, !.pg = p]]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* Gate::enter (engine.rs): running.compare_exchange(0, 1). A new run owes what a check point owes, also where it starts with the cursor
\* in the page its last run ended in (SStop).
SCas(c) ==
  /\ At(c, "s_cas") /\ ~running[c]
  /\ running' = [running EXCEPT ![c] = TRUE]
  /\ mustVer' = [mustVer EXCEPT ![c] = doneVer]
  /\ th' = [th EXCEPT ![c].pc = IF ~th[c].wr THEN "s_lay" ELSE IF M("racy_watch") THEN "s_wfn" ELSE "s_wmu"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, bud, doneVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* The compare_exchange finds the flag held by another thread's call (Hold): the run returns ARMU_ERR_BUSY before it has done anything.
SBusy(c) ==
  /\ At(c, "s_cas") /\ running[c]
  /\ th' = [th EXCEPT ![c] = Rest(c)]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* The copy of the watch under RawEngine::mu; a run with ARMU_RUN_MEM_HOOK and no watch gives up (ARMU_ERR_ARG).
SWmu(c) ==
  /\ At(c, "s_wmu") /\ mu = None
  /\ th' = [th EXCEPT ![c].pc = IF ewFn = 0 THEN "s_wfail" ELSE "s_lay", ![c].wf = ewFn, ![c].wu = ewUser]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SWfail(c) ==
  /\ At(c, "s_wfail")
  /\ running' = [running EXCEPT ![c] = FALSE]
  /\ th' = [th EXCEPT ![c] = AfterRun(c, FALSE)]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* racy_watch: two unlocked reads.
SWfn(c) ==
  /\ At(c, "s_wfn")
  /\ th' = [th EXCEPT ![c].pc = "s_wusr", ![c].wf = ewFn]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SWusr(c) ==
  /\ At(c, "s_wusr")
  /\ th' = [th EXCEPT ![c].pc = "s_lay", ![c].wu = ewUser]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* Pin::new (engine.rs): layout.load(SeqCst), then seen.store. cpu_run reads the exit addresses from the layout it loaded.
\* Mem::new, Remembered::start (vmem.rs): the pages the cpu remembers stay if they were remembered under that layout, and not for a run with a watch.
SLay(c) ==
  /\ At(c, "s_lay")
  /\ LET forget == (th[c].wr /\ ~M("near_unwatched")) \/ (gen # th[c].ng /\ ~M("kept_any_layout"))
     IN th' = [th EXCEPT ![c].pc = "s_seen", ![c].cl = gen, ![c].nr = IF forget THEN NoNear ELSE @, ![c].nw = IF forget THEN NoNear ELSE @,
                         ![c].ng = IF forget THEN 0 ELSE @]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SSeen(c) ==
  /\ At(c, "s_seen")
  /\ seen' = [seen EXCEPT ![c] = th[c].cl]
  /\ th' = [th EXCEPT ![c].pc = "s_stop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* Pin::new loads attn once. Without ATTN_CODE in it, and on the layout the last run ended on, the cursor starts in the page that run
\* ended in; else the note is cleared. run_loop: a pending stop request is consumed before any instruction: that load, then attn.fetch_and.
SStop(c) ==
  /\ At(c, "s_stop")
  /\ late' = [late EXCEPT ![c] = pend[c]]
  /\ LET take == (th[c].kg = th[c].cl \/ M("kept_code_any_layout")) /\ ("code" \notin attn[c] \/ M("kept_code_unchecked"))
     IN th' = [th EXCEPT ![c].pc = IF "stop" \in attn[c] THEN "s_stop2" ELSE "loop", ![c].cur = IF take THEN th[c].kc ELSE NoDec, ![c].kc = NoDec]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, viol, pst, owe, mk, tabs, frm>>
SStop2(c) ==
  /\ At(c, "s_stop2")
  /\ attn' = [attn EXCEPT ![c] = @ \ {"stop"}]
  /\ th' = [th EXCEPT ![c].pc = "exit_stop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* finish(YieldStop) and running.store(0). The request is answered; one that arrived since stays pending in attn.
ExitStop(c) ==
  /\ At(c, "exit_stop")
  /\ running' = [running EXCEPT ![c] = FALSE]
  /\ pend' = [pend EXCEPT ![c] = "stop" \in attn[c]]
  /\ late' = [late EXCEPT ![c] = FALSE]
  /\ th' = [th EXCEPT ![c] = AfterRun(c, TRUE)]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, viol, pst, owe, mk, tabs, frm>>

----------------------------------------------------------------------------
(* run_loop: the choices of the guest at the top of the loop. *)

\* An instruction without a memory access; pc then stays in the page or crosses into p (the next fetch misses the cursor).
Exec(c, p) ==
  /\ At(c, "loop") /\ Hit(c) /\ (p = th[c].pg => th[c].sl < Straight)
  /\ viol' = viol \cup ExecV(c)
  /\ th' = [th EXCEPT ![c].pg = p, ![c].sl = IF p = th[c].pg THEN @ + 1 ELSE @]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>
\* Flow::Taken: a taken branch to p, then check_attn.
Branch(c, p) ==
  /\ At(c, "loop") /\ Hit(c)
  /\ viol' = viol \cup ExecV(c)
  /\ th' = [th EXCEPT ![c].pg = p, ![c].sl = 0, ![c].k = "loop", ![c].pc = "ca1"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>
\* The cursor misses (the operation of the record is Op::NONE): check_attn, then fetch_near and fetch_page.
Miss(c) ==
  /\ At(c, "loop") /\ ~Hit(c)
  /\ th' = [th EXCEPT ![c].sl = 0, ![c].k = "fetch", ![c].pc = "ca1"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The cursor has the page of pc and the record of pc is empty (Chunk::load gives Op::NONE): the same miss, with the cursor kept until
\* the check point takes it (A11).
Empty(c) ==
  /\ At(c, "loop") /\ Hit(c)
  /\ th' = [th EXCEPT ![c].sl = 0, ![c].k = "fetch", ![c].pc = "ca1"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* An instruction with a memory access on page p, an ic ivau of p, a pair instruction, or one that ends the run with an event.
Kinds == {"rd", "wr", "ic", "ev"} \cup (IF M("early_invalidate") THEN {"aw"} ELSE {}) \cup (IF PairOps THEN {"pl"} ELSE {})
Instr(c, kind, p) ==
  /\ At(c, "loop") /\ Hit(c) /\ th[c].sl < Straight
  /\ kind \in {"wr", "aw"} => bud.writes < MaxWrites
  /\ kind = "rd" => p \in MapPages \/ Framed   \* a read of the direct region is one host load through View (vmem.rs): nothing to interleave
  /\ viol' = viol \cup ExecV(c) \cup V(Watching(c) /\ ((kind = "rd" /\ th[c].nr[p] # 0) \/ (kind = "wr" /\ p \in MapPages /\ th[c].nw[p] # 0)), "watch_unseen")
  /\ IF kind \in {"wr", "aw"} /\ p \in DirectPages /\ (~Framed \/ kind = "aw")
       THEN \* Mem::st and the atomics on the fast path: one host store, and no invalidation (mem.h: armu_mem_map_direct)
            /\ ver' = [ver EXCEPT ![CurL[p].blk] = @ + 1]
            /\ bud' = [bud EXCEPT !.writes = @ + 1]
            /\ th' = [th EXCEPT ![c].sl = @ + 1]
       ELSE \* Mem::ld and Mem::st outside the direct region (far_ld, far_st): a page the cpu remembers for the access is used without the
            \* layout (near: the block goes to tb, and the access is the host load of rd2 or the store, fence and nlive.load of wr2 and wr3).
            /\ ver' = ver
            /\ bud' = IF kind \in {"wr", "aw"} THEN [bud EXCEPT !.writes = @ + 1] ELSE bud
            \* In a frame region (Mem::ld and Mem::st through FrameView::at): the load of the pointer (fa1), then the host access (fa2); tv = 1 for a store.
            /\ th' = [th EXCEPT ![c].sl = @ + 1, ![c].tp = p,
                                ![c].tb = IF kind = "rd" THEN th[c].nr[p] ELSE IF kind = "wr" THEN th[c].nw[p] ELSE @,
                                ![c].tv = IF kind = "wr" /\ p \in DirectPages THEN 1 ELSE @,
                                ![c].pc = CASE kind \in {"rd", "wr"} /\ p \in DirectPages -> "fa1"
                                            [] kind = "rd" -> (IF th[c].nr[p] # 0 THEN "rd2" ELSE "rd1")
                                            [] kind = "wr" -> (IF th[c].nw[p] # 0 THEN "wr2" ELSE "wr1") [] kind = "aw" -> "aw1"
                                            [] kind = "ic" -> (IF p \in DirectPages THEN "ic2" ELSE "ic1") [] kind = "pl" -> "pl1" [] OTHER -> "x_peek"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>

----------------------------------------------------------------------------
(* check_attn (run.rs), a check point: Pin::checkpoint (engine.rs), through Mem::checkpoint. It takes the cursor first; with ATTN_CODE taken
   the cpu then stores the epoch in passed and collects (cw), and only then loads the layout and stores seen. Once the cpu has passed, the
   page that was under the cursor and the slot table of the layout it held may be freed: it holds neither (cl = -1), and the layout it
   loads next is the current one or a later one, which names no table retired so far. *)

\* attn.load(Relaxed). The check point begins: from here the cpu owes every invalidation that had returned, and a stop that had been requested.
CA1(c) ==
  /\ At(c, "ca1")
  /\ mustVer' = [mustVer EXCEPT ![c] = doneVer]
  /\ late' = [late EXCEPT ![c] = pend[c]]
  /\ th' = [th EXCEPT ![c].pc = IF attn[c] = {} THEN th[c].k ELSE "ca2", ![c].k = IF attn[c] = {} THEN "loop" ELSE @,
                      ![c].ca = IF M("stale_attn") THEN attn[c] ELSE @]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, revoked, pend, viol, pst, owe, mk, tabs, frm>>
\* Mem::checkpoint forgets the pages it remembers (Mem::forget), and Pin::checkpoint takes the word, attn.swap(0), and the cursor. With ATTN_CODE taken the cpu goes on to pass the epoch and collect (cw), and comes
\* back for the layout (ca3); k2 keeps where the run goes on after the check point.
CA2(c) ==
  /\ At(c, "ca2")
  /\ attn' = [attn EXCEPT ![c] = {}]
  /\ LET pass == Reclaim /\ "code" \in attn[c] /\ ~M("late_pass")
     IN th' = [th EXCEPT ![c].pc = IF pass THEN "cw" ELSE "ca3", ![c].ca = IF M("stale_attn") THEN @ ELSE attn[c], ![c].cur = NoDec,
                         ![c].nr = IF M("keep_near") THEN @ ELSE NoNear, ![c].nw = IF M("keep_near") THEN @ ELSE NoNear,
                         ![c].ng = IF M("keep_near") THEN @ ELSE 0,
                         ![c].cl = IF pass THEN -1 ELSE @, ![c].k2 = IF pass THEN th[c].k ELSE @, ![c].k = IF pass THEN "ca3" ELSE @]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* layout.load(Acquire)
CA3(c) ==
  /\ At(c, "ca3")
  /\ th' = [th EXCEPT ![c].pc = "ca4", ![c].cl = gen]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* seen.store; a stop ends the run once the check point is done. late_pass: the pass comes here, after the layout load.
CA4(c) ==
  /\ At(c, "ca4")
  /\ seen' = [seen EXCEPT ![c] = th[c].cl]
  /\ LET next == IF "stop" \in th[c].ca THEN "exit_stop" ELSE th[c].k
         pass == Reclaim /\ "code" \in th[c].ca /\ M("late_pass")
     IN th' = [th EXCEPT ![c].pc = IF pass THEN "cw" ELSE next, ![c].ca = {}, ![c].k = IF pass THEN next ELSE "loop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The drop of Running (engine.rs) after running.store(0): nretired.load; with pages on the retired list the thread collects (rw).
REnd(c) ==
  /\ At(c, "r_end")
  /\ th' = [th EXCEPT ![c] = IF NothingRetired \/ M("no_end_collect") THEN Rest(c) ELSE [Rest(c) EXCEPT !.pc = "rw", !.k = "idle"]]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* MuGuard::collect (engine.rs), under mu. passed is written and read under mu only, so the cpus that have passed every retired page and
\* slot table take no step; for each other cpu, one step: running.load. A retired page whose stamp a running cpu has not passed stays (bl),
\* and so does such a slot table (tk); after the last cpu the others are freed, mu is released and the caller goes on. A load of running that finds the cpu stopped states something
\* that stays true: a later run finds only the pages the table holds.
ScanSet(t) == IF M("skip_scan") THEN {} ELSE IF M("skip_self") THEN Cpus \ {t} ELSE Cpus
After(k) == IF k \in {"loop", "fetch", "exit_stop"} THEN "loop" ELSE k
\* The end of collect: every retired page outside bl and every retired slot table outside tk is freed, and the pages that stay are
\* renumbered (A7). ow = owe and tow = tabs.owe, after the caller's own pass.
Free(t, bl, ow, tk, tow) ==
  LET keep == {i \in PageIds : pst[i] = "live" \/ i \in bl}
      nr(i) == IF i \in keep THEN Cardinality({j \in keep : j <= i}) ELSE -1       \* the new number of page i
      old(n) == CHOOSE i \in keep : nr(i) = n
      re(d) == IF d.id = 0 THEN d ELSE [d EXCEPT !.id = IF @ = -1 THEN -1 ELSE nr(@)]
      rest == {i \in bl : \A j \in bl : i <= j}                                   \* the oldest retired page that stays, if any
  IN /\ mk' = IF mk.id = 0 \/ mk.id \in keep THEN [mk EXCEPT !.id = IF @ = 0 THEN 0 ELSE nr(@)]
              ELSE [id |-> IF rest = {} THEN 0 ELSE nr(CHOOSE i \in rest : TRUE), flip |-> ~mk.flip]
     /\ pst' = [n \in PageIds |-> IF n <= Cardinality(keep) THEN pst[old(n)] ELSE "free"]
     /\ owe' = [n \in PageIds |-> IF n <= Cardinality(keep) THEN ow[old(n)] ELSE {}]
     /\ tbl' = [p \in Pages |-> re(tbl[p])]
     /\ th' = [x \in Threads |->
                IF x # t THEN [th[x] EXCEPT !.cur = re(@), !.kc = re(@)]
                ELSE IF th[t].k = "idle" THEN [Rest(t) EXCEPT !.kc = re(@)]
                ELSE [th[t] EXCEPT !.pc = th[t].k, !.ri = {}, !.bl = {}, !.tk = {}, !.cur = re(@), !.kc = re(@),
                                   !.ca = IF M("drop_stop") /\ th[t].k = "ca3" THEN {} ELSE @,
                                   !.k = IF @ = "ca3" THEN th[t].k2 ELSE After(@), !.k2 = "loop"]]
     /\ tabs' = [tabs EXCEPT !.ret = tk, !.owe = [i \in 0..MaxOps |-> IF i \in tk THEN tow[i] ELSE {}], !.freed = @ \cup (tabs.ret \ tk)]
     /\ mu' = None
\* The start of collect by t, with mu taken.
Collect(t, ow, tow) ==
  LET need == {c \in ScanSet(t) : (\E i \in Pend : c \in ow[i]) \/ (\E i \in tabs.ret : c \in tow[i])}
  IN IF need = {} THEN Free(t, {}, ow, {}, tow)
     ELSE /\ mu' = t
          /\ owe' = ow
          /\ tabs' = [tabs EXCEPT !.owe = tow]
          /\ th' = [th EXCEPT ![t].pc = "col", ![t].ri = need, ![t].bl = {}, ![t].tk = {}]
          /\ UNCHANGED <<tbl, pst, mk>>
ColScan(t, c) ==
  /\ At(t, "col") /\ c \in th[t].ri
  /\ LET bl == th[t].bl \cup (IF running[c] THEN {i \in Pend : c \in owe[i]} ELSE {})
         tk == th[t].tk \cup (IF running[c] THEN {i \in tabs.ret : c \in tabs.owe[i]} ELSE {})
     IN IF th[t].ri # {c}
          THEN /\ th' = [th EXCEPT ![t].ri = @ \ {c}, ![t].bl = bl, ![t].tk = tk]
               /\ UNCHANGED <<mu, tbl, pst, owe, mk, tabs>>
          ELSE Free(t, bl, owe, tk, tabs.owe)
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, frm>>
\* Pin::checkpoint with ATTN_CODE taken (cw: MuGuard::pass, under mu the cpu stores the epoch in passed, then collects), and the drop of
\* Running with pages retired (rw: MuGuard::collect).
ColTake(c) ==
  /\ th[c].pc \in {"cw", "rw"} /\ mu = None
  /\ Collect(c, IF At(c, "cw") THEN [i \in PageIds |-> owe[i] \ {c}] ELSE owe, IF At(c, "cw") THEN [i \in 0..MaxOps |-> tabs.owe[i] \ {c}] ELSE tabs.owe)
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, frm>>

----------------------------------------------------------------------------
(* fetch_near and fetch_page (run.rs), page_install and fetch_slow (memory.rs). A miss calls fetch_near first, which is Fetch and
   FSlot with a hit, or two loads that change nothing: then the cpu is where it was, at "fetch", and fetch_page makes the steps below. *)

\* fetch_near, fetch_page: layout.load without the lock (Mem::latest, Mem::reload; Pin::latest), for the hostcall region and the direct region.
Fetch(c) ==
  /\ At(c, "fetch")
  /\ th' = [th EXCEPT ![c].pc = IF th[c].pg \in DirectPages THEN "f_slot" ELSE "f_slow", ![c].ch = gen]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* fetch_near, fetch_page: slots[idx].load without the lock, then the load of the record of pc in the page found (has = the record holds an
\* instruction). A record found in a page of the slot is executed without a test (SlotSound); an empty one sends the cpu to page_install.
\* exec_test_unlocked: the test of the executable ranges is made here, against the layout loaded in Fetch.
FSlot(c, has) ==
  /\ At(c, "f_slot")
  /\ LET miss == IF M("exec_test_unlocked") /\ "x" \notin lay[th[c].ch][th[c].pg].prot THEN "x_peek" ELSE "f_inst"
         hit == tbl[th[c].pg] # NoDec /\ has
     IN th' = [th EXCEPT ![c].ch = -1, ![c].pc = IF hit THEN "loop" ELSE miss, ![c].cur = IF hit THEN tbl[th[c].pg] ELSE NoDec]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* page_install: under mu, exec_at against the current layout: a page outside the executable ranges faults (ARMU_FAULT_FETCH | ARMU_FAULT_PROT).
\* Else take the page of the slot, or put a new one there (without memory for it the fetch faults), and fill the records from pc on
\* (direct_page, fill): the bytes are those of the direct region, which no change of the page map frees. A page that is there may lack
\* the chunk of pc: without memory for the chunk the fetch faults too.
FInst(c) ==
  /\ At(c, "f_inst") /\ mu = None
  /\ LET p == th[c].pg
     IN IF "x" \notin CurL[p].prot /\ ~M("exec_test_unlocked")
          THEN /\ th' = [th EXCEPT ![c].pc = "x_peek"]
               /\ UNCHANGED <<tbl, pst>>
        ELSE IF Framed /\ ~HasWord(p)                                       \* region_page: the page has no frame, ARMU_EV_NO_FRAME
          THEN /\ th' = [th EXCEPT ![c].pc = "x_peek"]
               /\ UNCHANGED <<tbl, pst>>
        ELSE IF tbl[p] # NoDec
          THEN /\ \/ th' = [th EXCEPT ![c].pc = "loop", ![c].cur = tbl[p]]
                  \/ ~HasFree /\ th' = [th EXCEPT ![c].pc = "x_peek"]       \* no memory for the chunk of pc
               /\ UNCHANGED <<tbl, pst>>
          ELSE IF ~HasFree
            THEN /\ th' = [th EXCEPT ![c].pc = "x_peek"]
                 /\ UNCHANGED <<tbl, pst>>
            ELSE LET d == [page |-> p, blk |-> CurL[p].blk, ver |-> ver[CurL[p].blk], id |-> NewId]
                 IN /\ tbl' = [tbl EXCEPT ![p] = d]
                    /\ pst' = Live(NewId)
                    /\ th' = [th EXCEPT ![c].pc = "loop", ![c].cur = d]
  /\ viol' = viol \cup V(Framed /\ frm[th[c].pg] = "word" /\ "x" \in CurL[th[c].pg].prot, "decode_unfilled")   \* fill reads the bytes of the frame
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, owe, mk, tabs, frm>>
\* fetch_slow: take mu, look the page up in the current layout and in the table. A page found there is filled from pc on in the same hold
\* of mu (fill): the bytes read are those of the mapping the current layout has, and nlive has counted the page since it entered the
\* table. A miss keeps mu and raises nlive before any byte is read.
FSlow(c) ==
  /\ At(c, "f_slow") /\ mu = None
  /\ LET p == th[c].pg
         e == CurL[p]
     IN IF e.blk = 0 \/ "x" \notin e.prot \/ (tbl[p] = NoDec /\ ~HasFree)
          THEN /\ th' = [th EXCEPT ![c].ch = -1, ![c].pc = "x_peek"]      \* ARMU_FAULT_FETCH; the last case: no memory for the page
               /\ UNCHANGED <<mu, nlive, viol>>
          ELSE IF tbl[p] # NoDec
            THEN /\ \/ th' = [th EXCEPT ![c].ch = -1, ![c].pc = "loop", ![c].cur = tbl[p]]
                    \/ ~HasFree /\ th' = [th EXCEPT ![c].ch = -1, ![c].pc = "x_peek"]   \* no memory for the chunk of pc
                 /\ viol' = viol \cup V(e.blk \in dead, "decode_freed")
                 /\ UNCHANGED <<mu, nlive>>
            ELSE /\ mu' = c
                 /\ nlive' = IF M("late_nlive") THEN nlive ELSE nlive + 1
                 /\ th' = [th EXCEPT ![c].ch = -1, ![c].pc = "fs_dec"]
                 /\ viol' = viol
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, tbl, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>
\* fetch_slow: the page enters the table and fill reads the bytes of the straight line at pc; then mu is released.
FsDec(c) ==
  /\ At(c, "fs_dec") /\ mu = c
  /\ LET p == th[c].pg
         b == CurL[p].blk
         d == [page |-> p, blk |-> b, ver |-> ver[b], id |-> NewId]
     IN /\ viol' = viol \cup V(b \in dead, "decode_freed")
        /\ pst' = Live(NewId)
        /\ IF M("late_nlive")
             THEN /\ th' = [th EXCEPT ![c].pc = "fs_ins", ![c].cur = d]
                  /\ UNCHANGED <<mu, tbl>>
             ELSE /\ th' = [th EXCEPT ![c].pc = "loop", ![c].cur = d]
                  /\ tbl' = [tbl EXCEPT ![p] = d]
                  /\ mu' = None
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, owe, mk, tabs, frm>>
\* late_nlive: the table and nlive change only after the bytes were read.
FsIns(c) ==
  /\ At(c, "fs_ins") /\ mu = c
  /\ tbl' = [tbl EXCEPT ![th[c].pg] = th[c].cur]
  /\ nlive' = nlive + 1
  /\ mu' = None
  /\ th' = [th EXCEPT ![c].pc = "loop"]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

----------------------------------------------------------------------------
(* Guest data accesses on the page path: slow_access and mem_miss (memory.rs), and the watch. *)

\* The first half of slow_access / mem_miss: layout.load without the lock (Mem::reload, Pin::latest) and the range check against that layout.
\* need = the permission, next = where a valid access continues (through the watch callback when the run has one).
\* Mem::learn (vmem.rs) is the same load and check for a load or a store of a run without a watch (from = rd1, wr1), and remembers the page,
\* with the generation of the layout of the last check point.
Check(c, from, need, next, watchFirst) ==
  /\ At(c, from)
  /\ LET e == CurL[th[c].tp]
         learn == ~Watching(c) /\ from \in {"rd1", "wr1"}
     IN IF e.blk = 0 \/ need \notin e.prot
          THEN th' = [th EXCEPT ![c].pc = "x_peek", ![c].tp = None]     \* ARMU_FAULT_READ / ARMU_FAULT_WRITE
          ELSE th' = [th EXCEPT ![c].ch = gen, ![c].tb = e.blk, ![c].k = next,
                                ![c].nr = IF learn /\ need = "r" THEN [@ EXCEPT ![th[c].tp] = e.blk] ELSE @,
                                ![c].nw = IF learn /\ need = "w" THEN [@ EXCEPT ![th[c].tp] = e.blk] ELSE @,
                                ![c].ng = IF learn THEN th[c].cl ELSE @,
                                ![c].pc = IF watchFirst /\ Watching(c) THEN "wcb" ELSE next]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

Rd1(c) == Check(c, "rd1", "r", "rd2", FALSE)
\* slow_access: copy_range reads the bytes; the watch of a read follows the copy.
Rd2(c) ==
  /\ At(c, "rd2")
  /\ viol' = viol \cup V(th[c].tb \in dead, "read_freed") \cup V("r" \in revoked[th[c].tb], "read_revoked")
  /\ th' = [th EXCEPT ![c].ch = -1, ![c].k = "loop", ![c].tp = None, ![c].tb = 0, ![c].pc = IF Watching(c) THEN "wcb" ELSE "loop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>

\* A store. Plain stores (slow_access) and, in the code, the atomic stores (mem_miss, then the store, then Mem::wrote) have the same order:
\* the bytes are written, then invalidate_pages runs.
Wr1(c) == Check(c, "wr1", "w", "wr2", TRUE)
Store(c, from, next) ==
  /\ At(c, from)
  /\ LET b == th[c].tb
     IN /\ viol' = viol \cup V(b \in dead, "write_freed") \cup V("w" \in revoked[b], "write_revoked")
        /\ ver' = [ver EXCEPT ![b] = @ + 1]
        /\ th' = [th EXCEPT ![c].ch = -1, ![c].tv = ver[b] + 1, ![c].pc = next]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>
Wr2(c) == Store(c, "wr2", "wr3")
\* invalidate_pages: nlive.load without the lock; zero ends the instruction.
Inval1(c, from, lock, next) ==
  /\ At(c, from)
  /\ th' = [th EXCEPT ![c].pc = IF nlive = 0 THEN next ELSE lock]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* invalidate_pages: under mu, drop_code_pages; if a page went, raise_attn (the Raise steps) before mu is released.
Inval2(c, from, next) ==
  /\ At(c, from) /\ mu = None
  /\ IF tbl[th[c].tp] # NoDec
       THEN /\ Drop(th[c].tp)
            /\ mu' = c
            /\ th' = [th EXCEPT ![c].pc = "raise", ![c].ri = Cpus, ![c].k = next]
       ELSE /\ th' = [th EXCEPT ![c].pc = next]
            /\ UNCHANGED <<mu, tbl, nlive, pst, owe, mk>>
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, tabs, frm>>
Wr3(c) == Inval1(c, "wr3", "wr4", "wdone")
Wr4(c) == Inval2(c, "wr4", "wdone")
\* The storing instruction is complete: from now on the write is one that "had returned".
WDone(c) ==
  /\ At(c, "wdone")
  /\ Done(th[c].tb, th[c].tv)
  /\ th' = [th EXCEPT ![c].pc = "loop", ![c].tp = None, ![c].tb = 0, ![c].tv = 0, ![c].k = "loop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* A load or a store in a frame region (A12). FrameView::at (vmem.rs), inline in Mem::ld and Mem::st, and seg_at (memory.rs) on the slow
\* side: the load of the pointer of the page. NULL ends the run with ARMU_EV_NO_FRAME (fault_of, finish), with nothing done.
FAcc1(c) ==
  /\ At(c, "fa1")
  /\ th' = [th EXCEPT ![c].pc = IF HasWord(th[c].tp) THEN "fa2" ELSE "x_peek", ![c].tp = IF HasWord(th[c].tp) THEN @ ELSE None, ![c].tv = IF HasWord(th[c].tp) THEN @ ELSE 0]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The host load or store through the pointer. A store drops no decoded code, as one to the direct region drops none.
FAcc2(c) ==
  /\ At(c, "fa2")
  /\ LET p == th[c].tp
     IN /\ viol' = viol \cup V(frm[p] = "word", "read_unfilled") \cup V(frm[p] \in {"none", "bytes"}, "read_freed")
        /\ ver' = IF th[c].tv = 1 THEN [ver EXCEPT ![CurL[p].blk] = @ + 1] ELSE ver
  /\ th' = [th EXCEPT ![c].pc = "loop", ![c].tp = None, ![c].tv = 0]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>

\* early_invalidate: an atomic store whose invalidation precedes the store.
Aw1(c) == Check(c, "aw1", "w", "aw2", TRUE)
Aw2(c) == Inval1(c, "aw2", "aw2m", "aw3")
Aw2m(c) == Inval2(c, "aw2m", "aw3")
Aw3(c) == Store(c, "aw3", "wdone")

\* sys::icivau: Mem::probe checks that the address is readable, then code_invalidate.
Ic1(c) == Check(c, "ic1", "r", "ic2", TRUE)
\* code_drop (memory.rs), the work of code_invalidate: under mu, clear the slot or drop the page; if a page went, raise_attn for every
\* cpu (the Raise steps). A range without a decoded page tells no cpu and stores no nlive (raise0: the rest of the hold of mu).
Invalidate(t, from, p, next) ==
  /\ At(t, from) /\ mu = None
  /\ Drop(p)
  /\ mu' = t
  /\ th' = [th EXCEPT ![t].pc = IF tbl[p] = NoDec THEN "raise0" ELSE "raise", ![t].ri = IF tbl[p] = NoDec THEN {} ELSE Cpus, ![t].k = next, ![t].ch = -1,
                      ![t].tb = CurL[p].blk, ![t].tv = IF CurL[p].blk = 0 THEN 0 ELSE ver[CurL[p].blk]]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, tabs, frm>>
\* code_drop found no decoded page: a caller outside a run collects all the same (code_invalidate), a cpu inside an instruction releases mu.
RaiseNone(t) ==
  /\ At(t, "raise0") /\ mu = t
  /\ IF Reclaim /\ (t \in Hosts \/ M("skip_self"))
       THEN Collect(t, owe, tabs.owe)
       ELSE /\ mu' = None
            /\ th' = [th EXCEPT ![t].pc = th[t].k]
            /\ UNCHANGED <<tbl, pst, owe, mk, tabs>>
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, frm>>
Ic2(c) == Invalidate(c, "ic2", th[c].tp, "icdone")
\* Flow::DropCursor: the cpu's own ic ivau is a check point for the code it invalidated.
IcDone(c) ==
  /\ At(c, "icdone")
  /\ Done(th[c].tb, th[c].tv)
  /\ mustVer' = [mustVer EXCEPT ![c] = doneVer']
  /\ th' = [th EXCEPT ![c].pc = "loop", ![c].cur = NoDec, ![c].tp = None, ![c].tb = 0, ![c].tv = 0, ![c].k = "loop"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* raise_attn (memory.rs): attn.fetch_or(ATTN_CODE) for one cpu of the list (CpuShared::raise, engine.rs); after the last one nlive is stored. A caller outside a run then
\* collects in the same hold of mu (publish, code_invalidate). A cpu inside an instruction does not: it has not passed the page it retired,
\* and collects at its next check point or at the end of its run.
Raise(t, c) ==
  /\ At(t, "raise") /\ c \in th[t].ri
  /\ attn' = [attn EXCEPT ![c] = @ \cup {"code"}]
  /\ IF th[t].ri # {c}
       THEN /\ th' = [th EXCEPT ![t].ri = @ \ {c}]
            /\ UNCHANGED <<mu, nlive, tbl, pst, owe, mk, tabs>>
       ELSE /\ nlive' = Count(tbl)
            /\ IF Reclaim /\ (t \in Hosts \/ M("skip_self"))
                 THEN Collect(t, owe, tabs.owe)
                 ELSE /\ mu' = None
                      /\ th' = [th EXCEPT ![t].ri = {}, ![t].pc = th[t].k]
                      /\ UNCHANGED <<tbl, pst, owe, mk, tabs>>
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, frm>>

\* The watch callback (slow_access, mem_miss): user code inside the run. It may call armu_cpu_request_stop and armu_mem_read (which takes mu), and returns.
Wcb(c) ==
  /\ At(c, "wcb")
  /\ viol' = viol \cup V(th[c].wf # th[c].wu, "watch_mismatch")
  /\ th' = [th EXCEPT ![c].pc = th[c].k, ![c].k = "loop"]
  /\ \/ UNCHANGED <<attn, pend, bud>>
     \/ /\ mu = None                               \* armu_mem_read: one critical section on the current layout
        /\ UNCHANGED <<attn, pend, bud>>
     \/ \E c2 \in Cpus :
          /\ bud.stops < MaxStops
          /\ attn' = [attn EXCEPT ![c2] = @ \cup {"stop"}]
          /\ pend' = [pend EXCEPT ![c2] = TRUE]
          /\ bud' = [bud EXCEPT !.stops = @ + 1]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, late, pst, owe, mk, tabs, frm>>

\* A pair of doublewords (mem_ops::exclp, lse::casp): PAIR_LOCK around host loads and stores. CoreExcl.tla has the monitor.
Pl1(c) ==
  /\ At(c, "pl1") /\ plock = None
  /\ plock' = c
  /\ th' = [th EXCEPT ![c].pc = "pl2"]
  /\ UNCHANGED <<mu, op, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
Pl2(c) ==
  /\ At(c, "pl2")
  /\ plock' = None
  /\ th' = [th EXCEPT ![c].pc = "loop"]
  /\ UNCHANGED <<mu, op, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

\* finish (run.rs): an event ends the run. peek_word reads the instruction word from a layout loaded without the lock; then running.store(0), the drop of Running (engine.rs).
XPeek(c) ==
  /\ At(c, "x_peek")
  /\ th' = [th EXCEPT ![c].pc = "x_read", ![c].ch = gen]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
XRead(c) ==
  /\ At(c, "x_read")
  /\ viol' = viol \cup V(lay[th[c].ch][th[c].pg].blk \in dead, "peek_freed")
  /\ th' = [th EXCEPT ![c].pc = "x_end", ![c].ch = -1]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, pst, owe, mk, tabs, frm>>
XEnd(c) ==
  /\ At(c, "x_end")
  /\ running' = [running EXCEPT ![c] = FALSE]
  /\ th' = [th EXCEPT ![c] = AfterRun(c, TRUE)]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

----------------------------------------------------------------------------
(* Calls of other threads. *)

\* edit (memory.rs), the body of armu_mem_map, armu_mem_unmap and armu_mem_protect: take op (RawEngine::change) and build the new layout from Change::current (build).
\* region_set_exec (memory.rs), the work of armu_mem_region_set_exec, has the same steps on a page of the direct region (exec_layout builds the layout):
\* xon puts the page into an executable range and does not wait; xoff takes it out, clears its slot (Pages::clear) and waits.
EditStart(h, mode, p, prot) ==
  /\ At(h, "idle") /\ (op = None \/ M("skip_op")) /\ bud.ops < MaxOps
  /\ LET old == CurL[p]
         ent == CASE mode = "map" -> [blk |-> NP + gen + 1, prot |-> Perms] [] mode = "unmap" -> [blk |-> 0, prot |-> {}]
                  [] mode = "xon" -> [blk |-> old.blk, prot |-> old.prot \cup {"x"}] [] mode = "xoff" -> [blk |-> old.blk, prot |-> old.prot \ {"x"}]
                  [] OTHER -> [blk |-> old.blk, prot |-> prot]
         wait == IF mode \in {"prot", "xon", "xoff"} THEN old.prot \ ent.prot # {} ELSE old.blk # 0
         dropc == (mode \in {"map", "unmap"} /\ old.blk # 0) \/ mode = "xoff"
                  \/ (mode = "prot" /\ "x" \in (old.prot \ ent.prot))
         split == dropc /\ (IF mode = "xoff" THEN M("split_exec_drop") ELSE M("split_drop"))
     IN /\ mode = "map" => prot = Perms
        /\ mode = "unmap" => prot = {} /\ old.blk # 0        \* nothing mapped: ARMU_OK without a change
        /\ mode = "prot" => old.blk # 0 /\ prot # old.prot  \* ARMU_ERR_UNMAPPED, or ARMU_OK without a change
        /\ mode \in {"xon", "xoff"} => prot = {} /\ ent.prot # old.prot   \* the same ranges: ARMU_OK without a change
        /\ th' = [th EXCEPT ![h].pc = IF split THEN "e2" ELSE "e3",
                            ![h].hop = [mode |-> mode, page |-> p, ent |-> ent, wait |-> wait, dropc |-> dropc, split |-> split, lost |-> old.prot \ ent.prot, gen |-> gen + 1, low |-> gen + 1, told |-> FALSE]]
  /\ op' = h
  /\ bud' = [bud EXCEPT !.ops = @ + 1]
  /\ UNCHANGED <<mu, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* split_drop: drop_code_pages in a critical section of its own. split_exec_drop: Pages::clear in one.
E2(h) ==
  /\ At(h, "e2") /\ mu = None
  /\ Drop(th[h].hop.page)
  /\ th' = [th EXCEPT ![h].pc = "e3"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, tabs, frm>>
\* publish (memory.rs), and the same hold of mu in region_set_exec: under mu, the decoded pages of the range go and the new layout becomes current (MuGuard::install, engine.rs); a change that waits then raises attn.
\* Permissions the new layout grants are the caller's intent from here on.
E3(h) ==
  /\ At(h, "e3") /\ mu = None
  /\ LET o == th[h].hop
     IN /\ gen' = gen + 1
        /\ lay' = [lay EXCEPT ![gen + 1] = [CurL EXCEPT ![o.page] = o.ent]]
        /\ tabs' = [tabs EXCEPT !.of[gen + 1] = tabs.of[gen]]
        /\ IF o.dropc /\ ~o.split THEN Drop(o.page) ELSE UNCHANGED <<tbl, nlive, pst, owe, mk>>
        /\ revoked' = IF o.ent.blk = 0 THEN revoked ELSE [revoked EXCEPT ![o.ent.blk] = @ \ o.ent.prot]
        /\ IF o.wait /\ ~M("no_raise")
             THEN /\ mu' = h
                  /\ th' = [th EXCEPT ![h].pc = "raise", ![h].ri = Cpus, ![h].k = "e5"]
             ELSE /\ mu' = mu
                  /\ th' = [th EXCEPT ![h].pc = IF o.wait THEN "e5" ELSE IF M("sweep_unscanned") THEN "e6" ELSE "g5"]
  /\ UNCHANGED <<op, plock, freedL, dead, ver, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, pend, late, viol, frm>>
\* quiesce (memory.rs): under mu, one cpu of the list per step: running.load and seen.load. A cpu that runs on an older layout ends the
\* scan, and the loop starts again; when no cpu does, the wait is over, and the sweep frees every layout before the current one (low is
\* the generation the change published).
\* direct, and a change that does not wait (edit and region_set_exec, through sweep_behind), make one such scan (g5) to its end: a cpu
\* that runs on an older layout is told to reload (attn.fetch_or(ATTN_LAYOUT), in the step of the two loads: the bit sends the cpu
\* through a check point as a stop request does, and no property depends on when it arrives), and low falls to the generation it
\* announced. A change that raised ATTN_CODE for every cpu after it published its layout (direct: told) raises nothing here: a cpu
\* found on an older layout has that bit pending. They do not wait: the sweep frees the layouts before low, and a later change frees what stays.
QScan(h, c) ==
  /\ th[h].pc \in {"e5", "g5"} /\ (mu = h \/ mu = None)
  /\ LET s == IF mu = h THEN th[h].ri ELSE Cpus
         stale == ~M("ignore_running") /\ running[c] /\ seen[c] < th[h].hop.gen
         low == IF stale /\ seen[c] < th[h].hop.low THEN seen[c] ELSE th[h].hop.low
     IN /\ c \in s
        /\ IF stale /\ At(h, "e5")
             THEN /\ mu' = None
                  /\ th' = [th EXCEPT ![h].ri = {}]
                  /\ attn' = attn
             ELSE /\ attn' = IF stale /\ ~th[h].hop.told THEN [attn EXCEPT ![c] = @ \cup {"layout"}] ELSE attn
                  /\ IF s = {c}
                       THEN /\ mu' = None
                            /\ th' = [th EXCEPT ![h].ri = {}, ![h].pc = "e6", ![h].k = "loop", ![h].hop.low = low]
                       ELSE /\ mu' = h
                            /\ th' = [th EXCEPT ![h].ri = s \ {c}, ![h].hop.low = low]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, tbl, nlive, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* sweep (memory.rs; MuGuard::sweep, engine.rs): under mu, free the layouts before low, all but the current one, and the memory no extent
\* of a layout that stays refers to. The caller's own memory is the caller's to free from the return on, which is no earlier.
\* sweep_all_behind: the layout of generation low goes too.
E6(h) ==
  /\ At(h, "e6") /\ mu = None
  /\ LET low == IF M("sweep_all_behind") /\ th[h].hop.low < gen THEN th[h].hop.low + 1 ELSE th[h].hop.low
     IN /\ freedL' = freedL \cup 0..(low - 1)
        /\ dead' = dead \cup {b \in 1..(NP + gen) : \A g \in low..(IF M("free_current") THEN gen-1 ELSE gen), p \in Pages : lay[g][p].blk # b}
  /\ th' = [th EXCEPT ![h].pc = "e7"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* edit, or region_set_exec, returns and releases op. A protect that removed permissions has returned, or a removal from the executable ranges: nobody may use them any more.
E7(h) ==
  /\ At(h, "e7")
  /\ op' = None
  /\ LET o == th[h].hop
     IN revoked' = IF o.mode \in {"prot", "xoff"} /\ o.wait THEN [revoked EXCEPT ![o.ent.blk] = @ \cup o.lost] ELSE revoked
  /\ th' = [th EXCEPT ![h] = Locals]
  /\ UNCHANGED <<mu, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, pend, late, viol, pst, owe, mk, tabs, frm>>

\* direct (memory.rs), the work of a armu_mem_map_direct that grows the region: take op; under mu, the decoded pages move to the slots of a new
\* table (the pages are the same: tbl), the new layout becomes current and the old table is retired (Pages::regrow), then raise_attn for
\* every cpu and collect. Then one scan of the cpus, and the sweep of the older layouts that none runs on (sweep_behind).
Grow(h) ==
  /\ At(h, "idle") /\ op = None /\ mu = None /\ bud.ops < MaxOps
  /\ op' = h /\ mu' = h
  /\ gen' = gen + 1
  /\ lay' = [lay EXCEPT ![gen + 1] = CurL]
  /\ tabs' = [tabs EXCEPT !.of[gen + 1] = gen + 1, !.ret = @ \cup {tabs.of[gen]}, !.owe[tabs.of[gen]] = Cpus]
  /\ bud' = [bud EXCEPT !.ops = @ + 1]
  /\ th' = [th EXCEPT ![h].pc = "raise", ![h].ri = Cpus, ![h].k = "g5", ![h].hop = [mode |-> "grow", wait |-> FALSE, gen |-> gen + 1, low |-> gen + 1, told |-> TRUE]]
  /\ UNCHANGED <<plock, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, frm>>

\* armu_code_invalidate, and armu_mem_write (which first writes the bytes in a critical section of mu and then calls code_invalidate).
HostInvalidate(h, p, write) ==
  /\ At(h, "idle") /\ bud.ops < MaxOps
  /\ write => mu = None /\ CurL[p].blk # 0 /\ bud.writes < MaxWrites
  /\ ver' = IF write THEN [ver EXCEPT ![CurL[p].blk] = @ + 1] ELSE ver
  /\ bud' = [bud EXCEPT !.ops = @ + 1, !.writes = IF write THEN @ + 1 ELSE @]
  /\ th' = [th EXCEPT ![h].pc = "hi1", ![h].tp = p]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
Hi1(h) == Invalidate(h, "hi1", th[h].tp, "hidone")
HiDone(h) ==
  /\ At(h, "hidone")
  /\ Done(th[h].tb, th[h].tv)
  /\ th' = [th EXCEPT ![h] = Locals]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The embedder writes guest memory through its own host pointer (the direct region, or memory it gave to armu_mem_map); it owes a armu_code_invalidate.
HostPoke(p) ==
  /\ bud.writes < MaxWrites /\ CurL[p].blk # 0
  /\ ver' = [ver EXCEPT ![CurL[p].blk] = @ + 1]
  /\ bud' = [bud EXCEPT !.writes = @ + 1]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, th, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The embedder gives page p of a frame region its frame (mem.h, armu_mem_map_frames; FrameTable::provide of engine.rs is this order
\* in the safe API): first the frame gets its bytes, then the pointer is stored. No call of the engine, at any time, from any thread.
\* word_before_bytes: the pointer first.
PageIn(p) ==
  /\ Framed
  /\ \/ /\ frm[p] = "none" /\ bud.ops < MaxOps
        /\ frm' = [frm EXCEPT ![p] = IF M("word_before_bytes") THEN "word" ELSE "bytes"]
        /\ bud' = [bud EXCEPT !.ops = @ + 1]
     \/ /\ frm[p] \in {"bytes", "word"}
        /\ frm' = [frm EXCEPT ![p] = "ready"]
        /\ bud' = bud
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, th, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs>>
\* The embedder takes the frame of page p away (mem.h, armu_mem_map_frames): only while no cpu is inside armu_cpu_run, and it calls
\* armu_code_invalidate for the page (Hi1, the Raise steps, HiDone) before the next run (StartRun). The bytes are gone: what the page
\* gets next is other bytes. evict_running: while cpus run. evict_no_invalidate: without the call, which the next run is owed all the same.
Evict(h, p) ==
  /\ Framed /\ At(h, "idle") /\ frm[p] = "ready" /\ bud.ops < MaxOps
  /\ (\A c \in Cpus : At(c, "idle")) \/ M("evict_running")
  /\ frm' = [frm EXCEPT ![p] = "none"]
  /\ ver' = [ver EXCEPT ![CurL[p].blk] = @ + 1]
  /\ bud' = [bud EXCEPT !.ops = @ + 1]
  /\ IF M("evict_no_invalidate")
       THEN /\ Done(CurL[p].blk, ver[CurL[p].blk] + 1)
            /\ th' = th
       ELSE /\ doneVer' = doneVer
            /\ th' = [th EXCEPT ![h].pc = "hi1", ![h].tp = p, ![h].hop = [mode |-> "evict"]]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, tbl, nlive, attn, running, seen, ewFn, ewUser, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs>>
\* armu_cpu_clear_exclusive, armu_sysreg_read, armu_sysreg_write, armu_event_text (api.rs), from a thread that is not the cpu's: Gate::enter
\* for the length of the call (ri = the cpu). The call reaches only what no step here reads (the monitor, the registers, the text), and it
\* announces no layout in seen. A compare_exchange that finds the cpu running changes nothing and is no step.
Hold(h, c) ==
  /\ At(h, "idle") /\ ~running[c] /\ bud.ops < MaxOps
  /\ running' = [running EXCEPT ![c] = TRUE]
  /\ bud' = [bud EXCEPT !.ops = @ + 1]
  /\ th' = [th EXCEPT ![h].pc = "hold", ![h].ri = {c}]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* The drop of Running: running.store(0), then the load of nretired and the collection of REnd.
HoldEnd(h) ==
  /\ At(h, "hold")
  /\ running' = [running EXCEPT ![CHOOSE c \in th[h].ri : TRUE] = FALSE]
  /\ th' = [th EXCEPT ![h] = IF Reclaim THEN [Locals EXCEPT !.pc = "r_end"] ELSE Locals]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
\* armu_cpu_request_stop (api.rs): attn.fetch_or(ATTN_STOP), from any thread.
RequestStop(c) ==
  /\ bud.stops < MaxStops
  /\ attn' = [attn EXCEPT ![c] = @ \cup {"stop"}]
  /\ pend' = [pend EXCEPT ![c] = TRUE]
  /\ bud' = [bud EXCEPT !.stops = @ + 1]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, running, seen, ewFn, ewUser, th, doneVer, mustVer, revoked, late, viol, pst, owe, mk, tabs, frm>>
\* set_hook (memory.rs), the work of armu_mem_set_hook: under mu, ARMU_ERR_BUSY if a cpu runs, else the two fields are written.
SetWatch(h, v) ==
  /\ Watch /\ At(h, "idle") /\ mu = None /\ bud.ops < MaxOps
  /\ mu' = h
  /\ bud' = [bud EXCEPT !.ops = @ + 1]
  /\ th' = [th EXCEPT ![h].pc = "sw_scan", ![h].ri = Cpus, ![h].tv = v]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SwScan(h, c) ==
  /\ At(h, "sw_scan") /\ c \in th[h].ri
  /\ IF running[c]
       THEN /\ mu' = None
            /\ th' = [th EXCEPT ![h] = Locals]
       ELSE /\ mu' = mu
            /\ th' = [th EXCEPT ![h].ri = @ \ {c}, ![h].pc = IF th[h].ri = {c} THEN "sw_fn" ELSE "sw_scan"]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SwFn(h) ==
  /\ At(h, "sw_fn")
  /\ ewFn' = th[h].tv
  /\ th' = [th EXCEPT ![h].pc = "sw_usr"]
  /\ UNCHANGED <<mu, op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewUser, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>
SwUsr(h) ==
  /\ At(h, "sw_usr")
  /\ ewUser' = th[h].tv
  /\ mu' = None
  /\ th' = [th EXCEPT ![h] = Locals]
  /\ UNCHANGED <<op, plock, gen, lay, freedL, dead, ver, tbl, nlive, attn, running, seen, ewFn, bud, doneVer, mustVer, revoked, pend, late, viol, pst, owe, mk, tabs, frm>>

----------------------------------------------------------------------------
ProtChoices == {Perms, {"x"}, {"r", "x"}, {"r", "w"}}

\* The steps of a cpu inside armu_cpu_run, and of a thread inside an engine call.
CpuStep(c) ==
  \/ SCas(c) \/ SBusy(c) \/ SWmu(c) \/ SWfail(c) \/ SWfn(c) \/ SWusr(c) \/ SLay(c) \/ SSeen(c) \/ SStop(c) \/ SStop2(c) \/ ExitStop(c)
  \/ (\E p \in Pages : Exec(c, p) \/ Branch(c, p) \/ (\E kind \in Kinds : Instr(c, kind, p)))
  \/ Miss(c) \/ Empty(c) \/ CA1(c) \/ CA2(c) \/ CA3(c) \/ CA4(c) \/ REnd(c) \/ ColTake(c) \/ (\E c2 \in Cpus : ColScan(c, c2))
  \/ Fetch(c) \/ (\E has \in BOOLEAN : FSlot(c, has)) \/ FInst(c) \/ FSlow(c) \/ FsDec(c) \/ FsIns(c)
  \/ FAcc1(c) \/ FAcc2(c) \/ Rd1(c) \/ Rd2(c) \/ Wr1(c) \/ Wr2(c) \/ Wr3(c) \/ Wr4(c) \/ WDone(c) \/ Aw1(c) \/ Aw2(c) \/ Aw2m(c) \/ Aw3(c)
  \/ Ic1(c) \/ Ic2(c) \/ IcDone(c) \/ (\E c2 \in Cpus : Raise(c, c2)) \/ RaiseNone(c) \/ Wcb(c) \/ Pl1(c) \/ Pl2(c) \/ XPeek(c) \/ XRead(c) \/ XEnd(c)
HostStep(h) ==
  \/ E2(h) \/ E3(h) \/ (\E c \in Cpus : QScan(h, c) \/ Raise(h, c) \/ SwScan(h, c) \/ ColScan(h, c)) \/ E6(h) \/ E7(h) \/ Hi1(h) \/ HiDone(h) \/ RaiseNone(h) \/ SwFn(h) \/ SwUsr(h)
  \/ HoldEnd(h) \/ REnd(h) \/ ColTake(h)
\* What the embedder decides to do.
Env ==
  \/ \E c \in Cpus, w \in (IF Watch THEN BOOLEAN ELSE {FALSE}), p \in Pages : StartRun(c, w, p)
  \/ \E h \in Hosts, p \in MapPages :
       \/ ("map" \in Calls /\ EditStart(h, "map", p, Perms))
       \/ ("unmap" \in Calls /\ EditStart(h, "unmap", p, {}))
       \/ ("protect" \in Calls /\ \E prot \in ProtChoices : EditStart(h, "prot", p, prot))
  \/ \E h \in Hosts, p \in Pages :
       \/ ("invalidate" \in Calls /\ HostInvalidate(h, p, FALSE))
       \/ ("write" \in Calls /\ HostInvalidate(h, p, TRUE))
  \/ ("grow" \in Calls /\ \E h \in Hosts : Grow(h))
  \/ ("exec" \in Calls /\ \E h \in Hosts, p \in DirectPages : EditStart(h, "xon", p, {}) \/ EditStart(h, "xoff", p, {}))
  \/ ("invalidate" \in Calls /\ \E p \in Pages : HostPoke(p))
  \/ ("frames" \in Calls /\ \E p \in DirectPages : PageIn(p))
  \/ ("evict" \in Calls /\ \E h \in Hosts, p \in DirectPages : Evict(h, p))
  \/ \E c \in Cpus : RequestStop(c)
  \/ ("hold" \in Calls /\ \E h \in Hosts, c \in Cpus : Hold(h, c))
  \/ \E h \in Hosts, v \in {0, 1, 2} : SetWatch(h, v)
\* Every thread is outside the engine: the end of a bounded behaviour, not a deadlock.
Idle == (\A t \in Threads : At(t, "idle")) /\ UNCHANGED vars

Next == (\E c \in Cpus : CpuStep(c)) \/ (\E h \in Hosts : HostStep(h)) \/ Env \/ Idle
Spec == Init /\ [][Next]_vars
FairSpec == Spec /\ (\A c \in Cpus : SF_vars(CpuStep(c))) /\ (\A h \in Hosts : SF_vars(HostStep(h)))

----------------------------------------------------------------------------
NoViolation == viol = {}
NoDecodeFreed == "decode_freed" \notin viol
NoWriteFreed == "write_freed" \notin viol
NoPeekFreed == "peek_freed" \notin viol
NoExecOldMapping == "exec_old_mapping" \notin viol
NoReadRevoked == "read_revoked" \notin viol
NoWriteRevoked == "write_revoked" \notin viol
NoReadUnfilled == "read_unfilled" \notin viol
\* run_loop keeps the layout of its last check point (cl) from the first load to the end of the run; ch is a layout loaded inside an instruction.
Ended(c) == th[c].pc \in {"r_end", "rw"} \/ (th[c].pc = "col" /\ th[c].k = "idle")   \* the drop of Running
UsesLayout(c) == th[c].pc \notin {"idle", "s_cas", "s_wmu", "s_wfail", "s_wfn", "s_wusr", "s_lay"} /\ ~Ended(c)
LayoutLive == \A c \in Cpus : (UsesLayout(c) => th[c].cl \notin freedL) /\ th[c].ch \notin freedL
\* Layout::slots is open to whoever holds a layout: the slot table of a layout a cpu holds is not freed.
SlotsLive == \A c \in Cpus : /\ (UsesLayout(c) /\ th[c].cl # -1 => tabs.of[th[c].cl] \notin tabs.freed)
                             /\ (th[c].ch # -1 => tabs.of[th[c].ch] \notin tabs.freed)
PublishedLive == \A p \in Pages : tbl[p] # NoDec => tbl[p].id \in {i \in PageIds : pst[i] = "live"}
NoOverlap == ~(\E h, j \in Hosts : h # j /\ At(h,"e3") /\ At(j,"hi1") /\
               th[h].hop.page = th[j].tp /\ tbl[th[j].tp] # NoDec)
\* A host building a layout must still own op when it goes to publish.
EditOwned == \A h \in Hosts : At(h,"e3") => op = h
TableSound == \A p \in MapPages : tbl[p] # NoDec => tbl[p].blk = CurL[p].blk
SlotSound == \A p \in DirectPages : tbl[p] # NoDec => "x" \in CurL[p].prot
\* The cursor of run_loop is the only way a cpu reads a decoded page, and fill writes only into a page it found in the table or in a slot
\* under mu, which is not retired. The note of a cpu outside a run (kc) may name a freed page: SStop decides whether it becomes a cursor.
PageLive == \A c \in Cpus : th[c].cur.id # -1
CpuSymmetry == Permutations(Cpus)
StopNotLost == \A c \in Cpus : pend[c] => \/ "stop" \in attn[c]
                                          \/ (th[c].pc \in {"ca3", "ca4", "cw", "col"} /\ "stop" \in th[c].ca)
                                          \/ (th[c].pc \in {"cw", "col"} /\ th[c].k = "exit_stop")
                                          \/ th[c].pc = "exit_stop"
StopBounded == \A c \in Cpus : late[c] => th[c].pc \in {"s_stop2", "ca2", "ca3", "ca4", "cw", "col", "exit_stop"}

\* Liveness (FairSpec): a requested stop ends the run, and every engine call returns, whatever the cpus outside a run do.
CallsReturn == \A h \in Hosts : ~At(h, "idle") ~> At(h, "idle")
\* A retired page is freed: by the next retirement, by the check point of the last cpu that had to pass its stamp, or by the end of that cpu's run.
\* The pages are renumbered, so the property follows one page by the ghost mk: a marked page does not stay marked for ever, and when it is freed
\* the mark moves at once to the oldest page still retired, so every retired page is marked in the end (configurations with Track = TRUE).
PagesFreed == \A b \in BOOLEAN : (mk.id # 0 /\ mk.flip = b) ~> (mk.id = 0 \/ mk.flip # b)
=============================================================================
