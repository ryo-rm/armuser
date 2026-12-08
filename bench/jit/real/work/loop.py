import sys
n = int(sys.argv[1])
acc = 0
parts = []
for i in range(1, n + 1):
    acc = (acc * 31 + i % 977) % 1000000007
    if i % 7 == 0:
        parts.append(format(acc, 'x'))
s = ",".join(parts)
cnt = sum(1 for w in s.split(",") if "ab" in w)
d = {}
for w in parts:
    d[w[:3]] = d.get(w[:3], 0) + 1
print(acc, len(s), cnt, len(d), max(d.values()))
