-------------------------- MODULE LinuxShareFile --------------------------
(* The shared object of a file (crates/linux/src/shared_file.rs, guest/shared.rs): its pages in memory, which of them are dirty, the page map of
   each process, and the file.

     latest[k]  the bytes page k of the file has for a program: the last store or write
     obj[k]     the bytes of the object's page, for the pages in memory
     host[k]    the bytes of the file on the host
     dirty      the pages that have to go to the file
     shown      the entries <<p, k>> of the page maps; wr those that let a store through
     past       the pages that lie past the end of the file

   Versions stand for bytes: two that are equal are the same bytes. The step relation is one action for each operation of the code. A call runs
   with every cpu stopped, so a write to the file and the patch of the object are one step. Mutation is "none" for the code, or names one wrong
   form of an operation, which a configuration shows to break an invariant. LinuxShareFileTrace.tla checks recorded runs with the same effects. *)
EXTENDS Integers, FiniteSets, Sequences, TLC

CONSTANTS Procs, Keys, Sizes, Versions, Mutation

VARIABLES latest, obj, host, dirty, shown, wr, past

vars == <<latest, obj, host, dirty, shown, wr, past>>

Resident == DOMAIN obj
Put(f, k, v) == (k :> v) @@ f
Get(f, k) == IF k \in DOMAIN f THEN f[k] ELSE 0
Without(f, S) == [x \in DOMAIN f \ S |-> f[x]]
On(S, K) == {e \in S : e[2] \in K}

(* ------------------------------ effects ------------------------------ *)
DoLoad(k) == obj' = Put(obj, k, Get(host, k)) /\ UNCHANGED <<latest, host, dirty, shown, wr, past>>
DoShow(p, k, w) ==
  /\ shown' = shown \cup {<<p, k>>}
  /\ wr' = IF w THEN wr \cup {<<p, k>>} ELSE wr \ {<<p, k>>}
  /\ UNCHANGED <<latest, obj, host, dirty, past>>
DoMark(k) == dirty' = dirty \cup {k} /\ UNCHANGED <<latest, obj, host, shown, wr, past>>
DoStore(k, v) == obj' = Put(obj, k, v) /\ latest' = Put(latest, k, v) /\ UNCHANGED <<host, dirty, shown, wr, past>>
(* A write call: the file, then the page if it is in memory. *)
DoWrite(k, v) ==
  /\ host' = Put(host, k, v) /\ latest' = Put(latest, k, v)
  /\ obj' = IF k \in Resident /\ Mutation # "write_no_patch" THEN Put(obj, k, v) ELSE obj
  /\ UNCHANGED <<dirty, shown, wr, past>>
(* A read into a mapping: the layer stores and marks. *)
DoLayerStore(k, v) ==
  /\ obj' = Put(obj, k, v) /\ latest' = Put(latest, k, v) /\ dirty' = dirty \cup {k}
  /\ UNCHANGED <<host, shown, wr, past>>
DoProtect(p, k) == wr' = wr \ {<<p, k>>} /\ UNCHANGED <<latest, obj, host, dirty, shown, past>>
DoWriteBack(k) == host' = Put(host, k, obj[k]) /\ UNCHANGED <<latest, obj, dirty, shown, wr, past>>
DoClean(k) == dirty' = dirty \ {k} /\ UNCHANGED <<latest, obj, host, shown, wr, past>>
DoHide(E) == shown' = shown \ E /\ wr' = wr \ E /\ UNCHANGED <<latest, obj, host, dirty, past>>
DoFree(k) == obj' = Without(obj, {k}) /\ UNCHANGED <<latest, host, dirty, shown, wr, past>>
(* The pages past the end of the file are P now: they read as zeros when they are part of it again. *)
DoResize(P) ==
  /\ past' = P
  /\ obj' = Without(obj, P)
  /\ dirty' = dirty \ P
  /\ host' = [k \in P |-> 0] @@ host
  /\ latest' = [k \in P |-> 0] @@ latest
  /\ UNCHANGED <<shown, wr>>

(* ------------------------------ the code ------------------------------ *)
Init ==
  /\ latest = [k \in Keys |-> 0] /\ host = [k \in Keys |-> 0] /\ obj = <<>>
  /\ dirty = {} /\ shown = {} /\ wr = {} /\ past \in {{k \in Keys : k >= n} : n \in Sizes}

In(k) == k \notin past
Load(k) == In(k) /\ k \notin Resident /\ DoLoad(k)
Show(p, k) == k \in Resident /\ In(k) /\ <<p, k>> \notin shown /\ DoShow(p, k, k \in dirty)
(* The first store through a page map faults: the page gets dirty and the entry lets stores through. *)
FirstStore(p, k) ==
  /\ <<p, k>> \in shown \ wr
  /\ dirty' = IF Mutation = "no_mark" THEN dirty ELSE dirty \cup {k}
  /\ wr' = wr \cup {<<p, k>>}
  /\ UNCHANGED <<latest, obj, host, shown, past>>
Store(p, k) == <<p, k>> \in wr /\ \E v \in Versions \ {latest[k]} : DoStore(k, v)
Write(k) == In(k) /\ \E v \in Versions \ {latest[k]} : DoWrite(k, v)
LayerStore(k) == k \in Resident /\ \E v \in Versions \ {latest[k]} : DoLayerStore(k, v)
Protect(p, k) == <<p, k>> \in wr /\ DoProtect(p, k)
WriteBack(k) == k \in dirty /\ k \in Resident /\ (Mutation = "no_protect" \/ On(wr, {k}) = {}) /\ DoWriteBack(k)
Clean(k) == k \in dirty /\ k \in Resident /\ host[k] = obj[k] /\ (Mutation = "no_protect" \/ On(wr, {k}) = {}) /\ DoClean(k)
Hide(p, k) == <<p, k>> \in shown /\ DoHide({<<p, k>>})
(* The last mapping is gone: what is dirty went to the file first. *)
Free(k) == k \in Resident /\ On(shown, {k}) = {} /\ (Mutation = "drop_no_flush" \/ k \notin dirty) /\ DoFree(k)
Resize(n) ==
  LET P == {k \in Keys : k >= n} IN
  /\ P # past /\ (Mutation = "no_hide" \/ On(shown, P) = {}) /\ DoResize(P)

Next ==
  \/ \E k \in Keys : Load(k) \/ Write(k) \/ LayerStore(k) \/ WriteBack(k) \/ Clean(k) \/ Free(k)
  \/ \E p \in Procs, k \in Keys : Show(p, k) \/ FirstStore(p, k) \/ Store(p, k) \/ Protect(p, k) \/ Hide(p, k)
  \/ \E n \in Sizes : Resize(n)

Spec == Init /\ [][Next]_vars

(* ----------------------------- invariants ----------------------------- *)
(* A page in memory has what a program sees of the file, a page that is not dirty is the same on the host, and no page map shows a page that is
   not in memory or lies past the end of the file. *)
FileAgree ==
  /\ \A k \in Resident : obj[k] = latest[k]
  /\ \A k \in DOMAIN latest : k \notin dirty => Get(host, k) = latest[k]
  /\ \A e \in shown : e[2] \in Resident /\ e[2] \notin past
(* What a store may have changed is marked, and is in memory until it is on the host. *)
DirtyNotLost ==
  /\ \A e \in wr : e[2] \in dirty
  /\ \A k \in DOMAIN latest : Get(host, k) # latest[k] => k \in dirty /\ k \in Resident
=============================================================================
