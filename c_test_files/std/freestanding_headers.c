// The freestanding headers, in the default (C23) mode: <stddef.h>,
// <stdint.h>, <limits.h>, <float.h>, <stdbool.h>, <stdarg.h>, <iso646.h>,
// <stdalign.h> and <stdnoreturn.h>, with the values gcc's copies define.
#include <stddef.h>
#include <stdint.h>
#include <limits.h>
#include <float.h>
#include <stdbool.h>
#include <stdarg.h>
#include <iso646.h>
#include <stdalign.h>
#include <stdnoreturn.h>

#if !__has_include(<stddef.h>) || !__has_include(<stdint.h>) || \
    !__has_include(<stdarg.h>) || !__has_include(<float.h>)
#error built-in freestanding headers must be found
#endif

_Static_assert(sizeof(size_t) == 8, "size_t width");
_Static_assert(sizeof(ptrdiff_t) == 8, "ptrdiff_t width");
_Static_assert(sizeof(wchar_t) == 4, "wchar_t width");
_Static_assert(sizeof(int32_t) == 4 && sizeof(uint64_t) == 8, "stdint widths");
_Static_assert(sizeof(int_least8_t) == 1 && sizeof(int_fast64_t) == 8, "least/fast widths");
_Static_assert(INT32_MAX == 2147483647, "INT32_MAX");
_Static_assert(UINT64_MAX == 18446744073709551615UL, "UINT64_MAX");
_Static_assert(INT64_MIN == -9223372036854775807L - 1, "INT64_MIN");
_Static_assert(CHAR_BIT == 8 && INT_MAX == 2147483647, "limits");
_Static_assert(FLT_MANT_DIG == 24 && DBL_MANT_DIG == 53 && LDBL_MANT_DIG == 64, "float.h");
_Static_assert(__bool_true_false_are_defined == 1, "stdbool feature macro");

static int sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    for (int i = 0; i < n; i++) s += va_arg(ap, int);
    va_end(ap);
    return s;
}

static int sum_copy(int n, ...) {
    va_list ap;
    va_start(ap, n);
    va_list copy;
    va_copy(copy, ap);
    int a = va_arg(ap, int);
    int b = va_arg(copy, int);
    va_end(copy);
    va_end(ap);
    return a == b;
}

struct S {
    char c;
    int i;
};

int main(void) {
    size_t s = 3;
    ptrdiff_t d = -1;
    wchar_t w = 65;
    if (s + (size_t)d != 2) return 1;
    if ((int)w != 65) return 2;
    if (NULL != 0) return 3;
    if (offsetof(struct S, i) != 4) return 4;
    if (INT8_MIN != -128 || UINT16_MAX != 65535 || INTPTR_MAX != 9223372036854775807L)
        return 5;
    if (INT8_C(3) != 3 || UINT64_C(5) != 5UL || INT64_C(-2) != -2L) return 6;
    if (SIZE_MAX != 18446744073709551615UL) return 7;
    if (SCHAR_MIN != -128 || SHRT_MAX != 32767 || USHRT_MAX != 65535) return 8;
    if (INT_MIN != -2147483647 - 1 || UINT_MAX != 4294967295U) return 9;
    if (LONG_MIN != -9223372036854775807L - 1 ||
        ULONG_MAX != 18446744073709551615UL ||
        ULLONG_MAX != 18446744073709551615ULL) return 10;
    if (CHAR_MAX != 127 || LLONG_MAX != 9223372036854775807LL) return 11;
    if (!(FLT_MAX > 0) || !(DBL_EPSILON > 0) || !(LDBL_MIN > 0)) return 12;
    if (FLT_RADIX != 2 || DBL_DIG != 15 || LDBL_DIG != 18) return 13;
    bool b = true;
    if (!b || false) return 14;
    if (sum(3, 1, 2, 3) != 6) return 15;
    if (!sum_copy(1, 9)) return 16;
    int x = 1 and 0;
    int y = 1 or 0;
    if (x || !y || not y) return 17;
    if (alignof(int) != 4) return 18;
    if (sizeof(max_align_t) < 16 || _Alignof(max_align_t) < 16) return 19;
    if (!__builtin_types_compatible_p(nullptr_t, nullptr_t)) return 20;
    if (0) unreachable();
    return 0;
}
