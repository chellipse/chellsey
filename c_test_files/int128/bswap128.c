// std: gnu23
// __builtin_bswap128: returns unsigned __int128, argument converted to
// unsigned __int128 first, constant-folded and at runtime.
#include <stdint.h>
#include <stdio.h>

static void p128(const char *tag, unsigned __int128 v) {
    printf("%s=%016llx%016llx\n", tag,
           (unsigned long long)(v >> 64), (unsigned long long)v);
}

_Static_assert(__builtin_bswap128(((unsigned __int128)0x0123456789abcdefULL << 64) |
                                   0xfedcba9876543210ULL) ==
               (((unsigned __int128)0x1032547698badcfeULL << 64) |
                0xefcdab8967452301ULL),
               "bswap128 folds");

int main(void) {
    volatile unsigned __int128 v =
        ((unsigned __int128)0x0123456789abcdefULL << 64) | 0xfedcba9876543210ULL;
    volatile __int128 sv = -1;
    volatile unsigned long long ull = 0x0123456789abcdefULL;
    printf("ty=%d,%d,%d,%d\n",
           _Generic(__builtin_bswap128(v), unsigned __int128: 1, default: 0),
           _Generic(__builtin_bswap128(1), unsigned __int128: 1, default: 0),
           _Generic(__builtin_bswap128(ull), unsigned __int128: 1, default: 0),
           _Generic(__builtin_bswap128(sv), unsigned __int128: 1, default: 0));
    p128("v", __builtin_bswap128(v));
    p128("one", __builtin_bswap128(1));
    p128("zero", __builtin_bswap128((unsigned __int128)0));
    p128("neg", __builtin_bswap128(sv));
    p128("ull", __builtin_bswap128(ull));
    p128("hi", __builtin_bswap128((unsigned __int128)1 << 127));
    p128("lo", __builtin_bswap128((unsigned __int128)0xff));
    return 0;
}
