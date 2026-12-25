------------------------ MODULE LinuxShareFileTrace ------------------------
(* The check of a run of the code against LinuxShareFile.tla (trace validation): the records of crates/linux/src/share_log.rs about the objects
   that hold files, each one effect of the model in the order the code made them, with the invariants checked after each; the records about other
   objects are passed over. A store of a cpu leaves no record, so an entry that lets stores through counts as stored to at once. Reaching a state
   with l past the last record violates TraceNotDone and accepts the trace. Required names kinds that the recording of a case must hold. *)
EXTENDS LinuxShareFile, LinuxShareLog

CONSTANT Required

VARIABLES l, at

ASSUME Len(Records) > 0 /\ \A k \in Required : \E r \in DOMAIN Records : Records[r].kind = k

Files == {Records[r].o : r \in {r \in DOMAIN Records : Records[r].kind = "file_size"}}
Stored == {"file_mark", "file_write", "file_clean", "file_patch", "file_load", "file_size"}
(* The pages that the records name. *)
Pages == {<<Records[r].o, Records[r].i>> : r \in {r \in DOMAIN Records : Records[r].kind \in Stored \ {"file_size"}}}
(* at: the page each entry of a page map shows. *)
Entry(p, v) == <<p, v>>
ShownAt(p, V) == {e \in DOMAIN at : e[1] = p /\ e[2] \in V}
EntriesOf(S) == {<<e, at[e]>> : e \in S}
Gone(S) == at' = [e \in DOMAIN at \ S |-> at[e]]
(* Entries of the model are <<entry, page>>, so that On finds those of a page. *)
(* Bytes no page had before. *)
Fresh == l + 1
Span(r) == r.v..(r.v + r.n - 1)
Same == UNCHANGED <<latest, obj, host, dirty, shown, wr, past, at>>

Stores(k) == obj' = Put(obj, k, Fresh) /\ latest' = Put(latest, k, Fresh)

Match(r) ==
  LET k == <<r.o, r.i>>
      e == Entry(r.p, r.v) IN
  CASE r.kind = "file_size" ->
         LET mine == {x \in Pages : x[1] = r.o}
             P == {x \in mine : x[2] >= r.i} IN
         /\ On(shown, P) = {}
         /\ past' = (past \ mine) \cup P
         /\ obj' = Without(obj, P) /\ dirty' = dirty \ P
         /\ host' = [x \in P |-> 0] @@ host /\ latest' = [x \in P |-> 0] @@ latest
         /\ UNCHANGED <<shown, wr, at>>
    [] r.kind = "file_load" -> k \notin Resident /\ k \notin past /\ DoLoad(k) /\ UNCHANGED at
    [] r.kind = "file_show" ->
         (* The second record of an entry, from the first store, names no page: it is the one the entry shows. *)
         LET x == IF r.o = 0 THEN at[e] ELSE k IN
         /\ x \in Resident
         /\ shown' = shown \cup {<<e, x>>}
         /\ wr' = IF r.q = 1 THEN wr \cup {<<e, x>>} ELSE wr
         /\ IF r.q = 1 THEN Stores(x) ELSE UNCHANGED <<obj, latest>>
         /\ at' = (e :> x) @@ at
         /\ UNCHANGED <<host, dirty, past>>
    [] r.kind = "file_mark" -> k \in Resident /\ DoMark(k) /\ UNCHANGED at
    [] r.kind = "file_protect" -> wr' = wr \ EntriesOf(ShownAt(r.p, Span(r))) /\ UNCHANGED <<latest, obj, host, dirty, shown, past, at>>
    [] r.kind = "file_write" -> k \in dirty /\ k \in Resident /\ DoWriteBack(k) /\ UNCHANGED at
    [] r.kind = "file_clean" -> k \in dirty /\ DoClean(k) /\ UNCHANGED at
    [] r.kind = "file_patch" -> k \in Resident /\ DoWrite(k, Fresh) /\ UNCHANGED at
    [] r.kind = "hide" -> DoHide(EntriesOf(ShownAt(r.p, Span(r)))) /\ Gone(ShownAt(r.p, Span(r)))
    [] r.kind \in {"hide_all", "drop"} ->
         LET S == {x \in DOMAIN at : x[1] = r.p} IN DoHide(EntriesOf(S)) /\ Gone(S)
    [] r.kind = "free" /\ r.o \in Files /\ k \in Resident -> On(shown, {k}) = {} /\ DoFree(k) /\ UNCHANGED at
    [] OTHER -> Same

TInit ==
  /\ latest = [k \in Pages |-> 0] /\ host = [k \in Pages |-> 0] /\ obj = <<>>
  /\ dirty = {} /\ shown = {} /\ wr = {} /\ past = Pages /\ at = <<>> /\ l = 1
TNext == l <= Len(Records) /\ Match(Records[l]) /\ PrintT(<<"next record", l + 1>>) /\ l' = l + 1

TraceNotDone == l <= Len(Records)
=============================================================================
