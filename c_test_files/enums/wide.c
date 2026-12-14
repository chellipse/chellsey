// Values past `int` widen the enum (a GNU extension gcc accepts in every
// mode): no negative value takes the smallest fitting unsigned type.
enum G { P = 2147483647, Q };
enum H { R = 4294967295U, S };
enum I { T = 9223372036854775807LL, U };
enum J { V = -1, W = 2147483648LL, Z };
int main(void) {
    if (P != 2147483647) return 1;
    if ((unsigned int)Q != 2147483648U) return 2;
    if (sizeof(enum G) != 4 || sizeof(P) != 4 || sizeof(Q) != 4) return 3;
    if ((unsigned long)Q != 2147483648UL) return 4;
    if (R != 4294967295LL) return 5;
    if ((unsigned long)S != 4294967296UL) return 6;
    if (sizeof(enum H) != 8 || sizeof(R) != 8) return 7;
    if (T != 9223372036854775807LL) return 8;
    if ((unsigned long)U != 9223372036854775808UL) return 9;
    if (sizeof(enum I) != 8) return 10;
    // A negative value takes the smallest fitting signed type.
    if (sizeof(enum J) != 8 || sizeof(V) != 8) return 11;
    if (Z != 2147483649LL) return 12;
    enum G g = Q;
    if ((unsigned long)g != 2147483648UL) return 13;
    return 0;
}
