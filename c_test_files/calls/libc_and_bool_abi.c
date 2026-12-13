/* Calls to libc functions, C23 empty-parens declarations `int f();`, and
   `_Bool` normalization across register (`rdi..r9`) and stack slots (7..12). */

int abs(int x);
long labs(long x);
int tolower(int c);
int toupper(int c);
int isdigit(int c);
void *memset(void *s, int c, unsigned long n);
int memcmp(void *a, void *b, unsigned long n);
void *malloc(unsigned long n);
void free(void *p);

/* C23: empty parameter list `()` is equivalent to `(void)`. */
int c23_empty_params();
int c23_empty_params(void) {
    return 19;
}

int bool_mix(
    _Bool b0, _Bool b1, _Bool b2, _Bool b3, _Bool b4, _Bool b5,
    _Bool s0, _Bool s1, _Bool s2, _Bool s3, _Bool s4, _Bool s5
) {
    return b0 * 1 + b1 * 2 + b2 * 4 + b3 * 8 + b4 * 16 + b5 * 32
         + s0 * 64 + s1 * 128 + s2 * 256 + s3 * 512 + s4 * 1024 + s5 * 2048;
}

int main(void) {
    if (abs(-42) != 42) return 1;
    if (labs(-5000000000l) != 5000000000l) return 2;
    if (tolower('Z') != 'z') return 3;
    if (toupper('a') != 'A') return 4;
    if (!isdigit('7') || isdigit('x')) return 5;

    unsigned char *a = (unsigned char *)malloc(32);
    unsigned char *b = (unsigned char *)malloc(32);
    if (!a || !b) return 6;
    memset(a, 0x5a, 32);
    memset(b, 0x5a, 32);
    if (memcmp(a, b, 32) != 0) return 7;
    b[31] = 0x5b;
    if (memcmp(a, b, 32) >= 0) return 8;
    free(a);
    free(b);

    if (c23_empty_params() != 19) return 9;

    /* Inputs whose low byte is 0 but 64-bit value is nonzero must normalize to 1. */
    long hi = 0x100000000l;
    unsigned long top = 0x8000000000000000ul;
    long zero = hi - 0x100000000l;
    int mask = bool_mix(
        hi, zero, 256, zero, top, -1,
        zero, hi, top, zero, 512, -256
    );
    /* bits set: 0, 2, 4, 5, 7, 8, 10, 11 => 1+4+16+32+128+256+1024+2048 = 3509 */
    if (mask != 3509) return 10;

    return 42;
}
