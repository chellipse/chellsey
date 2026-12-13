/* Macro replacement leaks the definition's leading whitespace instead of taking
   the invocation token's whitespace (N3220 6.10.5.1, 6.10.5.2p2). chellsey
   stringizes XS(/dev/N) as "/dev/ null" and fails to open it; gcc returns 42. */
#define N null
#define S(x) #x
#define XS(x) S(x)
int main(void) {
    int x =
#embed XS(/dev/N) if_empty(42)
    ;
    return x;
}
