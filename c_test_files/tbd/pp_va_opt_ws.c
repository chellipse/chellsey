/* Leading whitespace inside __VA_OPT__(...) leaks onto its first literal token
   (and whitespace before __VA_OPT__ is dropped; N3220 6.10.5.1p4, 6.10.5.2p2).
   chellsey stringizes XS(F(1)) as "/dev/ null" and fails; gcc returns 42. */
#define F(...) /dev/__VA_OPT__( null )
#define S(x) #x
#define XS(x) S(x)
int main(void) {
    int x =
#embed XS(F(1)) if_empty(42)
    ;
    return x;
}
