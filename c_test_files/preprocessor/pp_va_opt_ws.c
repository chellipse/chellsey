/* A `__VA_OPT__` body does not leak its own leading white space onto its first
   token, and white space before `__VA_OPT__` is preserved (N3220 6.10.5.1p4,
   6.10.5.2p2). */
#define F(...) /dev/__VA_OPT__( null )
#define G(a, ...) /dev/__VA_OPT__( a )
#define N null
#define S(x) #x
#define XS(x) S(x)
int main(void) {
    int a =
#embed XS(F(1)) if_empty(20)
    ;
    int b =
#embed XS(G(N, 1)) if_empty(22)
    ;
    return a + b;
}
