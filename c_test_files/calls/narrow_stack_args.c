/* Narrow arguments and return values in stack slots (7th parameter and
   beyond): unsigned char/short must zero-extend, signed char/short must
   sign-extend, and _Bool must convert by testing against zero (256 -> 1),
   in both directions across the call. A narrow-returning function that
   itself takes stack arguments must return a canonically extended value
   its caller can widen straight to int/long. */
long fchar7(int a, int b, int c, int d, int e, int f, char x) {
    return x;
}

long fuchar8(int a, int b, int c, int d, int e, int f, int g,
             unsigned char x) {
    return x;
}

long fshort9(int a, int b, int c, int d, int e, int f, int g, int h,
             short x) {
    return x;
}

long fbool7(int a, int b, int c, int d, int e, int f, _Bool x) {
    return x;
}

char ret_char7(int a, int b, int c, int d, int e, int f, int g) {
    return (char)(a + b + c + d + e + f + g + 150); /* 178 -> -78 */
}

unsigned short ret_ushort8(int a, int b, int c, int d, int e, int f,
                           int g, int h) {
    return (unsigned short)(70000 + h); /* 70001 -> 4465 */
}

_Bool ret_bool7(int a, int b, int c, int d, int e, int f, int g) {
    return 256;
}

int ident(int x) { return x; }

int main(void) {
    if (fchar7(0, 0, 0, 0, 0, 0, 200) != -56L) return 1;
    if (fuchar8(0, 0, 0, 0, 0, 0, 0, 511) != 255L) return 2;
    if (fshort9(0, 0, 0, 0, 0, 0, 0, 0, 40000) != -25536L) return 3;
    if (fbool7(0, 0, 0, 0, 0, 0, 256) != 1L) return 4;
    if (fbool7(0, 0, 0, 0, 0, 0, 0) != 0L) return 5;
    if (ident(ret_char7(1, 2, 3, 4, 5, 6, 7)) != -78) return 6;
    if (ret_ushort8(0, 0, 0, 0, 0, 0, 0, 1) != 4465) return 7;
    if (!ret_bool7(0, 0, 0, 0, 0, 0, 0)) return 8;
    if (ident(ret_bool7(0, 0, 0, 0, 0, 0, 0)) != 1) return 9;
    return 42;
}
