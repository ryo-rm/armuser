-------------------------- MODULE CoreJitGroups --------------------------
(* One cell is a decoded page's slot on one worker. Invalidation detaches a
   page from its mapping. Its slot and charge survive until collection, which
   the running cpu delays for every selected page. Publish abstracts the swaps
   within one worker after the host fills its table. Table entries are identified
   by module and cell; a retiring thread can leave an entry pending in its owner's table.
   Each module number also denotes its size in this finite instance. *)
EXTENDS Naturals, FiniteSets
CONSTANTS Cells, Groups, Limit, FirstWorker, FourPages
VARIABLES slot, refs, bytes, selected, detached, table, pending, installed
vars == <<slot, refs, bytes, selected, detached, table, pending, installed>>
ReleaseWhole == FALSE
Held(g, s) == Cardinality({c \in s : slot[c] = g})
Size(gs) == Cardinality(UNION {{<<g, i>> : i \in 1..g} : g \in gs})
Credit(s) == Size({g \in Groups : refs[g] > 0 /\ Held(g, s) = refs[g]})
Loading == {g \in Groups : selected[g] # {}}
Pinned == UNION {selected[g] : g \in Loading}
Workers(s) == {IF c \in FirstWorker THEN 1 ELSE 2 : c \in s}

Entries(g, s) == {<<g, c>> : c \in s}
Live(s) == {<<slot[c], c>> : c \in {x \in s : slot[x] # 0}}
HostLoads == UNION {Entries(g, selected[g]) : g \in installed}
(* The larger instance explores a pair replaced by four entries on both workers and unmaps their
   common first page. The smaller instance explores arbitrary subsets. *)
Candidates(g) == IF ~FourPages THEN SUBSET Cells
                 ELSE CASE g = 1 -> {{1, 2}} [] g = 2 -> {1..4}
                        [] g = 3 -> {{5, 6}} [] OTHER -> {5..8}
Invalidations == IF FourPages THEN {{1, 5}} ELSE {{c} : c \in Cells}

Init == /\ slot = [c \in Cells |-> 0]
        /\ refs = [g \in Groups |-> 0]
        /\ table = {} /\ pending = {} /\ installed = {}
        /\ bytes = 0 /\ selected = [g \in Groups |-> {}] /\ detached = {}

Reserve(g, s) == /\ Entries(g, s) \cap table = {}
                 /\ ~FourPages \/ g \notin {2, 4} \/ Held(g - 1, s) = 2
                 /\ g \notin Loading /\ refs[g] = 0 /\ s # {}
                 /\ s \cap detached = {} /\ Cardinality(Workers(s)) = 1
                 /\ Workers(s) \cap Workers(Pinned) = {}
                 /\ Workers(s) \cap Workers({x[2] : x \in pending}) = {}
                 /\ bytes + g <= Limit + Credit(s)
                 /\ bytes' = bytes + g /\ selected' = [selected EXCEPT ![g] = s]
                 /\ UNCHANGED <<slot, refs, detached, table, pending, installed>>
Install(g) == /\ g \in Loading \ installed
              /\ installed' = installed \cup {g}
              /\ table' = table \cup Entries(g, selected[g])
              /\ UNCHANGED <<slot, refs, bytes, selected, detached, pending>>
Abort(g) == /\ g \in Loading /\ bytes' = bytes - g
            /\ selected' = [selected EXCEPT ![g] = {}]
            /\ table' = table \ Entries(g, selected[g]) /\ installed' = installed \ {g}
            /\ UNCHANGED <<slot, refs, detached, pending>>
Publish(g) == LET s == selected[g] IN
              /\ g \in installed /\ table' = table \ Live(s)
              /\ installed' = installed \ {g} /\ UNCHANGED pending
              /\ bytes' = bytes - Credit(s)
              /\ slot' = [c \in Cells |-> IF c \in s THEN g ELSE slot[c]]
              /\ refs' = [h \in Groups |-> IF h = g THEN Cardinality(s)
                                           ELSE refs[h] - Held(h, s)]
              /\ selected' = [selected EXCEPT ![g] = {}] /\ UNCHANGED detached
Invalidate(s) == /\ s \cap detached = {} /\ detached' = detached \cup s
                 /\ UNCHANGED <<slot, refs, bytes, selected, table, pending, installed>>
Collect(c) == LET g == slot[c] IN
              /\ c \in detached
              /\ \A page \in Invalidations : c \in page => page \cap Pinned = {}
              /\ bytes' = IF g # 0 /\ (ReleaseWhole \/ refs[g] = 1) THEN bytes - g ELSE bytes
              /\ refs' = IF g = 0 THEN refs ELSE [refs EXCEPT ![g] = @ - 1]
              /\ slot' = [slot EXCEPT ![c] = 0] /\ detached' = detached \ {c}
              /\ IF FourPages THEN /\ pending' = pending \cup Live({c}) /\ table' = table
                              ELSE /\ table' = table \ Live({c}) /\ pending' = pending
              /\ UNCHANGED <<selected, installed>>

Drain(w) == LET entries == {x \in pending : x[2] \in w} IN
            /\ entries # {} /\ w \cap Pinned = {} /\ pending' = pending \ entries /\ table' = table \ entries
            /\ UNCHANGED <<slot, refs, bytes, selected, detached, installed>>

Next == (\E g \in Groups : \E s \in Candidates(g) : Reserve(g, s))
        \/ (\E g \in Groups : Install(g) \/ Abort(g) \/ Publish(g))
        \/ (\E s \in Invalidations : Invalidate(s))
        \/ (\E c \in Cells : Collect(c))
        \/ (\E w \in {FirstWorker, Cells \ FirstWorker} : Drain(w))
Spec == Init /\ [][Next]_vars
Accounts == /\ \A g \in Groups : refs[g] = Held(g, Cells)
            /\ bytes = Size({g \in Groups : refs[g] > 0}) + Size(Loading)
            /\ table = Live(Cells) \cup HostLoads \cup pending
            /\ pending \cap (Live(Cells) \cup HostLoads) = {}
            /\ bytes <= Limit + Credit(Pinned)
=============================================================================
