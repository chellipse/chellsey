// flags: -std=c23
// Bundled C23 header macros: <limits.h>, <stdint.h>, <stddef.h>, <stdarg.h>,
// <float.h> (INFINITY/NAN/*_SNAN and FLT32_* gating), <stdalign.h>, <tgmath.h>.
#include <limits.h>
#include <stdint.h>
#include <stddef.h>
#include <stdarg.h>
#include <float.h>
#include <stdalign.h>
#include <tgmath.h>
#include <stdio.h>

#if __STDC_VERSION_LIMITS_H__ != 202311L
#error __STDC_VERSION_LIMITS_H__
#endif
#if __STDC_VERSION_STDINT_H__ != 202311L
#error __STDC_VERSION_STDINT_H__
#endif
#if __STDC_VERSION_STDDEF_H__ != 202311L
#error __STDC_VERSION_STDDEF_H__
#endif
#if __STDC_VERSION_STDARG_H__ != 202311L
#error __STDC_VERSION_STDARG_H__
#endif
#if __STDC_VERSION_FLOAT_H__ != 202311L
#error __STDC_VERSION_FLOAT_H__
#endif
#if __STDC_VERSION_TGMATH_H__ != 202311L
#error __STDC_VERSION_TGMATH_H__
#endif

#if defined(FLT32_MAX) || defined(FLT64_MAX) || defined(FLT128_MAX) || defined(FLT16_MAX)
#error FLT*_MAX must be gated on __STDC_WANT_IEC_60559_TYPES_EXT__
#endif

#if defined(alignas) || defined(alignof) || defined(__alignas_is_defined) \
    || defined(__alignof_is_defined) || defined(__alignas_defined) \
    || defined(__alignof_defined)
#error <stdalign.h> must not define alignment macros in C23
#endif

int main(void) {
    printf("lim=%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n",
           BOOL_MAX, BOOL_WIDTH,
           CHAR_WIDTH, SCHAR_WIDTH, UCHAR_WIDTH,
           SHRT_WIDTH, USHRT_WIDTH,
           INT_WIDTH, UINT_WIDTH,
           LONG_WIDTH, ULONG_WIDTH,
           LLONG_WIDTH, ULLONG_WIDTH);
    printf("std=%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n",
           INT8_WIDTH, UINT8_WIDTH, INT16_WIDTH, UINT16_WIDTH,
           INT32_WIDTH, UINT32_WIDTH, INT64_WIDTH, UINT64_WIDTH,
           INT_LEAST8_WIDTH, UINT_LEAST64_WIDTH,
           INT_FAST8_WIDTH, UINT_FAST64_WIDTH,
           INTPTR_WIDTH, UINTPTR_WIDTH,
           INTMAX_WIDTH, UINTMAX_WIDTH,
           PTRDIFF_WIDTH, SIG_ATOMIC_WIDTH, SIZE_WIDTH);
    printf("wc=%d,%d\n", WCHAR_WIDTH, WINT_WIDTH);
    printf("flt=%d,%d,%d,%d,%d\n",
           INFINITY > 1e30f,
           NAN != NAN,
           _Generic(FLT_SNAN, float: 1, default: 0),
           _Generic(DBL_SNAN, double: 1, default: 0),
           _Generic(LDBL_SNAN, long double: 1, default: 0));
    return 0;
}
