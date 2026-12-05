#!/bin/bash
# deadline.sh SECONDS CMD ARGS... : run CMD, killed by SIGALRM (exit status 142) after SECONDS. Used so that a mutant whose retry loop never ends is RED, not a hang (macOS has no timeout(1)).
exec perl -e 'alarm shift @ARGV; exec @ARGV or die "deadline.sh: $!"' "$@"
