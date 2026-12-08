local n = tonumber(arg[1])
local acc, parts = 0, {}
for i = 1, n do
  acc = (acc * 31 + i % 977) % 1000000007
  if i % 7 == 0 then parts[#parts + 1] = string.format("%x", acc) end
end
local s = table.concat(parts, ",")
local cnt = 0
for w in s:gmatch("[0-9a-f]+") do if w:find("ab") then cnt = cnt + 1 end end
local up = s:upper():gsub("A", "z")
print(acc, #s, cnt, #up)
