/* Macro replacement takes its leading white space from the invocation token,
   not the definition (N3220 6.10.5.1, 6.10.5.2p2). */
#define N null
#define DEV /dev
#define EMPTY
#define JOIN(a, b) a/b
#define S(x) #x
#define XS(x) S(x)
int main(void) {
    int a =
#embed XS(/dev/N) if_empty(10)
    ;
    int b =
#embed XS(DEV/N) if_empty(11)
    ;
    int d =
#embed XS(JOIN(DEV, N EMPTY)) if_empty(9)
    ;
    return a + b + d;
}
