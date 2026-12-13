/* When #embed's resource operand comes from a macro, chellsey macro-expands
   the parameters twice (once in resource_operand and again in embed), turning
   `M` into a macro call to G(5) instead of a C call (N3220 6.10.4.1p6-7).
   gcc returns 105; chellsey returns 15. */
int G(int x) { return x + 100; }
#define F "/dev/null"
#define LPAREN (
#define G(x) ((x) + 10)
#define M G LPAREN 5)
int main(void) {
    int x =
#embed F if_empty(M)
    ;
    return x;
}
