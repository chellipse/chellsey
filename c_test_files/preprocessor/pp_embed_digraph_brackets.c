/* `#embed` balanced-token scanning treats digraphs `<:`, `:>`, `<%`, `%>` as
   the brackets they spell (N3220 6.4.6p3, 6.10.4.1p1). */
int main(void) {
    int a[3];
    a[0] = 7;
    a[1] = 11;
    a[2] = 13;
    int x =
#embed "/dev/null" if_empty(a[0:>)
    ;
    int y =
#embed "/dev/null" if_empty(a<:1])
    ;
    int z =
#embed "/dev/null" if_empty(a<:2:>)
    ;
    int s = 0;
#embed "/dev/null" if_empty(<% s += x + y + z; })
#embed "/dev/null" if_empty({ s += 1; %>)
#embed "/dev/null" if_empty(<% s += 2; %>)
    return s;
}
