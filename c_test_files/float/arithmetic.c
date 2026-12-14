/* `+ - * /` on float and double, the usual arithmetic conversions with
   integer operands, and float arithmetic happening in float (FLT_EVAL_METHOD
   0), not in a wider type. */

int putchar(int c);

void put_uint(unsigned long long v) {
    if (v >= 10)
        put_uint(v / 10);
    putchar('0' + (int)(v % 10));
}

int main(void) {
    float big = 16777216.0f; /* 2^24: the next float is 2^24 + 2 */
    if (big + 1.0f != big) return 1;
    double dbig = big;
    if (dbig + 1.0 == dbig) return 2;
    if (big + 1 != big) return 3; /* the int converts to float */
    if (big + 1.0 == big) return 4; /* the float converts to double */

    float third = 1.0f / 3.0f;
    if (third == 1.0 / 3.0) return 5;
    if ((double)third != (double)(float)(1.0 / 3.0)) return 6;
    float x = 0.1f;
    float sq = x * x;
    double dsq = (double)x * x;
    if (sq == dsq) return 7;
    if (sq != (float)dsq) return 8;

    if (7 / 2 != 3 || 7 / 2.0 != 3.5 || 7.0f / 2 != 3.5f || 7 / 2.0f != 3.5) return 9;
    unsigned u = 3;
    if (u - 4.5 != -1.5) return 10; /* the unsigned value 3 converts, not a wrapped one */
    long long big_int = 9007199254740993LL; /* 2^53 + 1 rounds to even */
    if (big_int * 1.0 != 9007199254740992.0) return 11;
    if (10.0 - 4.0 - 3.0 != 3.0) return 12; /* left associative */
    if (2.0 * 3.0 + 4.0 / 8.0 != 6.5) return 13;

    double inf = 1.0 / 0.0;
    if (!(inf > 1.7976931348623157e308)) return 14;
    if (-inf >= -1.7976931348623157e308) return 15;
    double nan = inf - inf;
    if (nan == nan) return 16;
    if (inf * 0.0 == inf * 0.0) return 17;
    if (1.0 / inf != 0.0) return 18;
    if (1.7976931348623157e308 * 2 != inf) return 19;
    float fmax = 3.4028234663852886e38f;
    if (fmax * 2.0f != (float)inf) return 20; /* overflows in float */
    if (fmax * 2.0 == inf) return 21; /* ... but not in double */
    if (0x1p-1074 / 2.0 != 0.0) return 22;
    if (0x1p-149f * 0.5f != 0.0f) return 23;

    double acc = 0.0;
    for (int i = 1; i <= 100; i++)
        acc = acc + 1.0 / i;
    put_uint((unsigned long long)(acc * 1e12));
    putchar('\n');
    float facc = 0.0f;
    for (int i = 0; i < 1000; i++)
        facc = facc + 0.1f;
    put_uint((unsigned long long)(facc * 1e6f));
    putchar('\n');
    return 0;
}
