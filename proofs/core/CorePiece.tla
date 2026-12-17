----------------------------- MODULE CorePiece -----------------------------
(* One permanent, contiguous 64 KiB piece of sixteen 4 KiB pages.
   guest.rs starts with the backing allocated and initialized. Each release
   store makes one pointer visible. A run samples pointer zero once, as in
   Mem::stack_view, and can then use the resulting view for any page.
   The set abstracts addresses and assumes acquire visibility. No eviction,
   partial piece, competing publisher or compiled cache is represented. *)
EXTENDS Naturals
CONSTANT FirstEarly
VARIABLES published, view, accessed
vars == <<published, view, accessed>>
Pages == 0..15
Init == published = {} /\ view = "outside" /\ accessed = {}
Publish ==
    /\ published # Pages
    /\ LET i == CHOOSE j \in Pages \ published : \A k \in Pages \ published : j >= k
       IN published' = published \cup {IF FirstEarly /\ published = {} THEN 0 ELSE i}
    /\ UNCHANGED <<view, accessed>>
Enter ==
    /\ view = "outside"
    /\ view' = IF 0 \in published THEN "direct" ELSE "frames"
    /\ UNCHANGED <<published, accessed>>
Access(i) ==
    /\ view # "outside" /\ accessed = {}
    /\ view = "direct" \/ i \in published
    /\ accessed' = {i}
    /\ UNCHANGED <<published, view>>
Next == Publish \/ Enter \/ (\E i \in Pages : Access(i))
Spec == Init /\ [][Next]_vars
PublishedBeforeAccess == accessed \subseteq published
=============================================================================
