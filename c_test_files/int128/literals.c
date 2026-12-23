// std: gnu23
// Integer literal typing at the 64/128-bit boundary, as gcc does it:
// a decimal constant past LLONG_MAX takes the signed __int128 type (with
// an `L`/`LL` suffix likewise), and a constant past ULLONG_MAX wraps
// modulo 2^64 with its type chosen from the wrapped value.
#include <stdint.h>
#include <stdio.h>

#if 18446744073709551616ULL == 0 && 340282366920938463463374607431768211455ULL == 18446744073709551615ULL
#define PP_WRAP_OK 1
#else
#define PP_WRAP_OK 0
#endif

#define TY(x)                                                                 \
    _Generic((x), int: 1, unsigned int: 2, long: 3, unsigned long: 4,        \
             long long: 5, unsigned long long: 6, __int128: 7,               \
             unsigned __int128: 8, default: 0)

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag,
           (unsigned long long)(v >> 64), (unsigned long long)v);
}

int main(void) {
    printf("ppwrap=%d\n", PP_WRAP_OK);
    // decimal past LLONG_MAX (but within ULLONG_MAX): signed __int128
    printf("d63 ty=%d sz=%zu\n", TY(9223372036854775808), sizeof(9223372036854775808));
    printf("d64m ty=%d\n", TY(18446744073709551615));
    printf("d63L ty=%d d63LL ty=%d\n", TY(9223372036854775808L),
           TY(9223372036854775808LL));
    printf("d63U ty=%d d63ULL ty=%d\n", TY(9223372036854775808U),
           TY(9223372036854775808ULL));
    __int128 sd = 9223372036854775808;
    p128("d63_val", (unsigned __int128)sd);
    p128("d63_divm1", (unsigned __int128)(9223372036854775808 / -1));
    p128("d64m_val", (unsigned __int128)18446744073709551615);
    p128("d64m_divm1", (unsigned __int128)(18446744073709551615 / -1));
    // within-range hex keeps its unsigned candidate
    printf("hex63 ty=%d hex64m ty=%d\n", TY(0x8000000000000000ULL),
           TY(0xffffffffffffffff));
    // past ULLONG_MAX: wrap modulo 2^64, type from the wrapped value
    printf("w64 ty=%d val=%lld\n", TY(18446744073709551616),
           (long long)18446744073709551616);
    printf("w64p1 ty=%d val=%lld\n", TY(18446744073709551617),
           (long long)18446744073709551617);
    printf("w10_30 ty=%d\n", TY(1000000000000000000000000000000));
    p128("w10_30_val", (unsigned __int128)(unsigned long long)1000000000000000000000000000000);
    printf("w127m ty=%d sz=%zu\n", TY(170141183460469231731687303715884105727),
           sizeof(170141183460469231731687303715884105727));
    p128("w127m_val", (unsigned __int128)170141183460469231731687303715884105727);
    printf("w128m ty=%d\n", TY(340282366920938463463374607431768211455));
    p128("w128m_val", (unsigned __int128)340282366920938463463374607431768211455);
    printf("whex64 ty=%d val=%lld\n", TY(0x10000000000000000),
           (long long)0x10000000000000000);
    printf("whex64p1 ty=%d val=%lld\n", TY(0x10000000000000001),
           (long long)0x10000000000000001);
    printf("whex127m ty=%d\n", TY(0x7fffffffffffffffffffffffffffffff));
    p128("whex127m_val", (unsigned __int128)(unsigned long)0x7fffffffffffffffffffffffffffffff);
    printf("suf ty=%d,%d,%d,%d\n", TY(18446744073709551616ULL),
           TY(18446744073709551616LL), TY(18446744073709551616U),
           TY(18446744073709551617ULL));
    p128("suf_ull_val", (unsigned __int128)(unsigned long long)18446744073709551617ULL);
    // octal and binary wrap the same way
    printf("woct ty=%d val=%lld\n", TY(02000000000000000000000),
           (long long)02000000000000000000000);
    printf("wbin ty=%d val=%lld\n",
           TY(0b10000000000000000000000000000000000000000000000000000000000000000),
           (long long)0b10000000000000000000000000000000000000000000000000000000000000000);
    return 0;
}
