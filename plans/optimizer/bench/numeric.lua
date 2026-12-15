local s=0.0
for iter=1,1200 do
  local a={} for i=1,200 do a[i]=iter*i*0.001 end
  for rep=1,20 do
    for i=1,200 do local x=a[i]; s=s+math.sin(x)*math.cos(x)+x*x-i end
  end
end
print(s)
