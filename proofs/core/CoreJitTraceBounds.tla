------------------------- MODULE CoreJitTraceBounds -------------------------
(* Size the model from the same prepared prefix used by CoreJitTrace. TLC caches Prepared before evaluating CoreJit's bounds.
   Keep the fold's local names distinct from model variables so TLC recognizes the fold as constant. *)
EXTENDS CoreJitTraceData
CONSTANT TraceCase

Trace == Prepared.out
Final == Prepared.s
TrPairs == TraceCase \in {"groups","promote"}
TrThreads == 1..Cardinality(DOMAIN Final.threads)
TrFreeOnly == TrThreads \ Final.runners
TrNums == 0..Final.maxW
TrSlots == 1..AtLeastOne(Cardinality(Named))
TrPages == 1..AtLeastOne(Cardinality(DOMAIN Final.guest))
TrModPages == IF TraceCase = "install_race" THEN [i \in DOMAIN BundleGuestPages |-> 0]
              ELSE IF BundleGuestPages = <<>> THEN <<1>>
              ELSE [i \in DOMAIN BundleGuestPages |-> Get(Final.guest,BundleGuestPages[i],0)]
TrModCount == Len(TrModPages)
TrDecoded == 1..Final.peak
TrEngines == 1..AtLeastOne(Cardinality(DOMAIN Final.engines))
TrCpus == 1..AtLeastOne(Cardinality(DOMAIN Final.cpus))
TrStores == Final.stores
TrVer == TrStores+1
TrNew == Final.news
TrMaxCalls == Final.calls
TrCalls == Final.names
TrRestores == Final.restores
TrRedo == Final.misses
TrRefuses == Final.refused
=============================================================================
