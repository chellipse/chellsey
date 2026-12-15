math.randomseed(42)
local s=0
for iter=1,3000 do
  local t={} for i=1,500 do t[i]=math.random(1000000) end
  table.sort(t)
  for i=1,500 do s=s+t[i]%97 end
end
print(s)
