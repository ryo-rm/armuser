import sys
import subprocess
import random
import string
from pathlib import Path

data = Path("build/loops")
rng = random.Random(1)
words = ["".join(rng.choice(string.ascii_lowercase) for _ in range(rng.randrange(2, 10))) for _ in range(3000)]
with (data / "text").open("wb") as output:
    while output.tell() < 2_000_000:
        line = " ".join(rng.choice(words) for _ in range(rng.randrange(3, 15)))
        output.write(f"{line} {rng.randrange(100000)}\n".encode())
(data / "bin").write_bytes(random.Random(2).randbytes(4_000_000))

workloads = [
    ("wc", "/text"),
    ("sha256sum", "/bin"),
    ("md5sum", "/bin"),
    ("gzip", "-c", "/text"),
    ("sort", "/text"),
    ("grep", "-c", "-E", "a[bc]+d.*[0-9]7$", "/text"),
    ("awk", 'BEGIN{for(i=0;i<60000;i++){s+=i*i%7;if(i%1000==0)t=t substr("abc",i%3+1,1)} print s, length(t)}'),
    ("sed", "-n", r"s/\([a-z]*\) \([a-z]*\)/\2 \1/;$p", "/text"),
]
for program, args in [("busybox", args) for args in workloads] + [("accumulate", ()), ("histogram", ())]:
    command = ["node", "--no-warnings", "bench/a32/jit.mjs", "--cpu", "--work", sys.argv[1], program, *args]
    runs = [subprocess.check_output(command, text=True).split() for _ in range(2)]
    if runs[0][1:] != runs[1][1:]:
        raise ValueError(f"inconsistent results for {program} {args}")
    ms = sum(int(run[0]) for run in runs) / 2000
    print("plain", args[0] if args else program, f"{ms:.1f} ms", *runs[0][1:], flush=True)
