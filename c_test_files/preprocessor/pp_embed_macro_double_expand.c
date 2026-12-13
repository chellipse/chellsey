/* `#embed` macro-expands its directive line exactly once whether the resource
   name is literal or produced by a macro (N3220 6.10.4.1p6-7). */
int G(int x) { return x + 100; }
#define F "/dev/null"
#define B "byte.bin"
#define LPAREN (
#define G(x) ((x) + 10)
#define M G LPAREN 5)
int main(void) {
    int a =
#embed F if_empty(M)
    ;
    int b =
#embed "/dev/null" if_empty(M)
    ;
    int c =
#embed B limit(1) prefix(M + )
    ;
    return (a + b + c) & 255;
}
