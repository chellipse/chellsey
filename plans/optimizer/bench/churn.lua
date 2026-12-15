local s=0
for iter=1,8000 do
  local t={}
  for i=1,100 do t["k"..i]="x"..(i*iter); t[i]="v"..i end
  for i=1,100 do s=s+#t["k"..i]+#t[i] end
  local str=table.concat(t,",",1,50); s=s+#str
end
print(s)
