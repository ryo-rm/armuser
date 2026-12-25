---------------------------- MODULE LinuxShare ----------------------------
(* Shared memory objects (crates/linux/src/shared.rs, guest/shared.rs): the records that say which page of which object a page of a process
   shows, the page map of each process's engine, and the frames of the objects.

     rec[p]  the records of process p: virtual page -> <<object, page of the object>>
     pt[p]   the page map of its engine, for those pages: virtual page -> frame
     obj     the frames of the objects: <<object, page>> -> frame
     freed   the frames that were given back, gone the object pages that had them
     size    the objects that were resized: their size in pages
     wrec    the records <<p, v>> that may be written
     sealed  the objects that no view may write any more

   The step relation is one action for each operation of the code. Mutation is "none" for the code, or names one wrong form of an operation,
   which a configuration shows to break an invariant. LinuxShareTrace.tla checks recorded runs with the same effects. Memory adds what the objects
   of memory files do beyond fork: a view of an object that has one already, views without write permission, ftruncate and the seal against
   writing; a configuration has it or the two objects, not both, which keeps the states few enough to check all of them. *)
EXTENDS Integers, FiniteSets, Sequences, TLC

CONSTANTS Procs, Slots, Objects, Pages, Memory, Mutation

VARIABLES rec, pt, obj, freed, gone, used, size, wrec, sealed

vars == <<rec, pt, obj, freed, gone, used, size, wrec, sealed>>

(* Functions with a domain that grows and shrinks; <<>> is the empty one. *)
Of(f, p) == IF p \in DOMAIN f THEN f[p] ELSE <<>>
Put(f, p, g) == (p :> g) @@ f
Without(f, S) == [x \in DOMAIN f \ S |-> f[x]]
Image(f) == {f[x] : x \in DOMAIN f}

(* ------------------------------ effects ------------------------------ *)
Past(e) == e[1] \in DOMAIN size /\ e[2] >= size[e[1]]
At(p, V) == {<<p, v>> : v \in V}
AllOf(p) == {e \in wrec : e[1] = p}

(* The pages V of p, in order from v0, show object o from its page i0 on; w: they may be written. *)
DoMap(p, V, v0, o, i0, w) ==
  /\ rec' = Put(rec, p, [v \in V |-> <<o, i0 + (v - v0)>>] @@ Of(rec, p))
  /\ used' = used \cup {o}
  /\ wrec' = IF w THEN wrec \cup At(p, V) ELSE wrec \ At(p, V)
  /\ UNCHANGED <<pt, obj, freed, gone, size, sealed>>
DoAlloc(o, i, f) ==
  /\ obj' = <<o, i>> :> f @@ obj /\ gone' = gone \ {<<o, i>>}
  /\ UNCHANGED <<rec, pt, freed, used, size, wrec, sealed>>
DoShow(p, v, f) == pt' = Put(pt, p, (v :> f) @@ Of(pt, p)) /\ UNCHANGED <<rec, obj, freed, gone, used, size, wrec, sealed>>
DoHide(p, V) == pt' = Put(pt, p, Without(Of(pt, p), V)) /\ UNCHANGED <<rec, obj, freed, gone, used, size, wrec, sealed>>
DoUnmap(p, V) ==
  /\ rec' = Put(rec, p, Without(Of(rec, p), V)) /\ wrec' = wrec \ At(p, V)
  /\ UNCHANGED <<pt, obj, freed, gone, used, size, sealed>>
(* The records of the pages V move by d pages. *)
DoMove(p, V, d) ==
  /\ rec' = Put(rec, p, [w \in {v + d : v \in V} |-> Of(rec, p)[w - d]] @@ Without(Of(rec, p), V))
  /\ wrec' = (wrec \ At(p, V)) \cup {<<p, v + d>> : v \in {u \in V : <<p, u>> \in wrec}}
  /\ UNCHANGED <<pt, obj, freed, gone, used, size, sealed>>
DoFork(c, p) ==
  /\ rec' = Put(rec, c, Of(rec, p)) /\ pt' = Put(pt, c, <<>>)
  /\ wrec' = (wrec \ AllOf(c)) \cup {<<c, e[2]>> : e \in AllOf(p)}
  /\ UNCHANGED <<obj, freed, gone, used, size, sealed>>
DoHideAll(p) == pt' = Put(pt, p, <<>>) /\ UNCHANGED <<rec, obj, freed, gone, used, size, wrec, sealed>>
DoDrop(p) ==
  /\ rec' = Put(rec, p, <<>>) /\ pt' = Put(pt, p, <<>>) /\ wrec' = wrec \ AllOf(p)
  /\ UNCHANGED <<obj, freed, gone, used, size, sealed>>
DoFree(o, i, f) ==
  /\ obj' = Without(obj, {<<o, i>>})
  /\ freed' = freed \cup {f}
  /\ gone' = gone \cup {<<o, i>>}
  /\ UNCHANGED <<rec, pt, used, size, wrec, sealed>>
DoSize(o, n) ==
  /\ size' = Put(size, o, n)
  /\ gone' = IF o \in DOMAIN size /\ n > size[o] THEN {e \in gone : e[1] # o \/ e[2] < size[o]} ELSE gone
  /\ UNCHANGED <<rec, pt, obj, freed, used, wrec, sealed>>
DoSeal(o) == sealed' = sealed \cup {o} /\ UNCHANGED <<rec, pt, obj, freed, gone, used, size, wrec>>

(* ------------------------------ the code ------------------------------ *)
Init ==
  /\ rec = <<>> /\ pt = <<>> /\ obj = <<>> /\ freed = {} /\ gone = {} /\ used = {}
  /\ size = <<>> /\ wrec = {} /\ sealed = {}

(* A frame is never used twice, so the number of them bounds the frees: ftruncate would free and make pages without end. *)
Frames == 1..(IF Memory THEN 3 ELSE 8)
NewFrames(n) == {F \in SUBSET (Frames \ (Image(obj) \cup freed)) : Cardinality(F) = n}
NewFrame == CHOOSE f \in Frames \ (Image(obj) \cup freed) : TRUE

Mapped(p, v) == v \in DOMAIN Of(rec, p)
Shown(p, v) == v \in DOMAIN Of(pt, p)
Holds(o) == \E p \in Procs : \E v \in DOMAIN Of(rec, p) : Of(rec, p)[v][1] = o
ShownPast(o, n) == \E p \in DOMAIN pt : \E v \in DOMAIN pt[p] : Of(rec, p)[v][1] = o /\ Of(rec, p)[v][2] >= n
Writes(p, o) == \E e \in AllOf(p) : Of(rec, p)[e[2]][1] = o
Rights == IF Memory THEN BOOLEAN ELSE {FALSE}
MayMap(o, w) == Mutation = "map_sealed" \/ ~w \/ o \notin sealed

(* mmap makes a new object. *)
Map(p, v, o, i, w) == ~Mapped(p, v) /\ o \notin used /\ DoMap(p, {v}, v, o, i, w)
View(p, v, o, i, w) == ~Mapped(p, v) /\ Holds(o) /\ MayMap(o, w) /\ DoMap(p, {v}, v, o, i, w)
(* A first touch by any process makes the page of the object, then shows it. *)
Alloc(p, v) ==
  /\ Mapped(p, v) /\ Of(rec, p)[v] \notin DOMAIN obj \cup gone /\ ~Past(Of(rec, p)[v]) /\ Image(obj) \cup freed # Frames
  /\ DoAlloc(Of(rec, p)[v][1], Of(rec, p)[v][2], NewFrame)
Show(p, v) == Mapped(p, v) /\ Of(rec, p)[v] \in DOMAIN obj /\ ~Past(Of(rec, p)[v]) /\ DoShow(p, v, obj[Of(rec, p)[v]])
Hide(p, v) == Shown(p, v) /\ DoHide(p, {v})
Unmap(p, v) == Mapped(p, v) /\ (Mutation = "no_hide" \/ ~Shown(p, v)) /\ DoUnmap(p, {v})
Move(p, v, w) == Mapped(p, v) /\ ~Mapped(p, w) /\ (Mutation = "move_leaves" \/ ~Shown(p, v)) /\ DoMove(p, {v}, w - v)
(* The child of a fork has the records; its page map gets a page at its first touch. *)
Fork(p, c) ==
  /\ DOMAIN Of(rec, p) # {} /\ DOMAIN Of(rec, c) = {} /\ p # c
  /\ IF Mutation = "fork_copies"
     THEN \E F \in NewFrames(Cardinality(DOMAIN Of(pt, p))) :
            \E g \in [DOMAIN Of(pt, p) -> F] :
              rec' = Put(rec, c, Of(rec, p)) /\ pt' = Put(pt, c, g) /\ UNCHANGED <<obj, freed, gone, used, size, wrec, sealed>>
     ELSE DoFork(c, p)
Exit(p) == DOMAIN Of(rec, p) # {} /\ DoDrop(p)
(* The last record of an object frees its pages. *)
Free(o, i) ==
  /\ <<o, i>> \in DOMAIN obj /\ (Mutation = "free_on_unmap" \/ ~Holds(o) \/ (Past(<<o, i>>) /\ ~ShownPast(o, i)))
  /\ DoFree(o, i, obj[<<o, i>>])
Resize(o, n) ==
  /\ Holds(o) /\ (IF o \in DOMAIN size THEN size[o] # n ELSE TRUE)
  /\ (Mutation = "shrink_no_hide" \/ ~ShownPast(o, n)) /\ DoSize(o, n)
Seal(p, o) ==
  /\ Holds(o) /\ o \notin sealed
  /\ IF Mutation = "seal_own" THEN ~Writes(p, o) ELSE \A q \in Procs : ~Writes(q, o)
  /\ DoSeal(o)

Next ==
  \/ \E p \in Procs, v \in Slots, o \in Objects, i \in Pages, w \in Rights : Map(p, v, o, i, w)
  \/ \E p \in Procs, v \in Slots : Alloc(p, v) \/ Show(p, v) \/ Hide(p, v) \/ Unmap(p, v)
  \/ \E p \in Procs, v \in Slots, w \in Slots : Move(p, v, w)
  \/ \E p \in Procs, c \in Procs : Fork(p, c)
  \/ \E p \in Procs : Exit(p)
  \/ \E o \in Objects, i \in Pages : Free(o, i)
  \/ /\ Memory
     /\ \/ \E p \in Procs, v \in Slots, o \in Objects, i \in Pages, w \in Rights : View(p, v, o, i, w)
        \/ \E o \in Objects, n \in 0..Cardinality(Pages) : Resize(o, n)
        \/ \E p \in Procs, o \in Objects : Seal(p, o)

Spec == Init /\ [][Next]_vars

(* ----------------------------- invariants ----------------------------- *)
(* What a page map shows is the one frame of the object page that the process's record names, and no frame serves two object pages. *)
OneBacking ==
  /\ \A p \in DOMAIN pt : \A v \in DOMAIN pt[p] :
       /\ v \in DOMAIN Of(rec, p)
       /\ Of(rec, p)[v] \in DOMAIN obj
       /\ pt[p][v] = obj[Of(rec, p)[v]]
  /\ \A a \in DOMAIN obj : \A b \in DOMAIN obj : obj[a] = obj[b] => a = b
(* No page map shows a frame that was freed, and no record names an object page that was. *)
NoFreeWhileShown ==
  /\ \A p \in DOMAIN pt : \A v \in DOMAIN pt[p] : pt[p][v] \notin freed
  /\ \A p \in DOMAIN rec : \A v \in DOMAIN rec[p] : rec[p][v] \notin gone \/ Past(rec[p][v])
NoViewPastEnd == \A p \in DOMAIN pt : \A v \in DOMAIN pt[p] : ~Past(Of(rec, p)[v])
SealHolds == \A e \in wrec : Of(rec, e[1])[e[2]][1] \notin sealed
=============================================================================
