// std: c17
#include <stdio.h>

#if defined(__STDC_NO_COMPLEX__) && defined(__STDC_IEC_559_COMPLEX__)
#error __STDC_IEC_559_COMPLEX__ defined alongside __STDC_NO_COMPLEX__
#endif

#ifdef __SIZEOF_INT128__
typedef __uint128_t big_u;
#else
typedef unsigned long long big_u;
#endif

int main(void) {
    big_u x = 42;
    printf("%llu\n", (unsigned long long)x);
    return 0;
}
