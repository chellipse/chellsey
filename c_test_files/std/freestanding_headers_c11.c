// std: c11
// The freestanding headers before C23: <stdbool.h> and <stdalign.h>
// provide bool/true/false and alignas/alignof as macros, `va_start` still
// takes the last named parameter, and <stddef.h> has no `nullptr_t` or
// `unreachable` yet.
#include <stddef.h>
#include <stdint.h>
#include <limits.h>
#include <float.h>
#include <stdbool.h>
#include <stdarg.h>
#include <stdalign.h>
#include <stdnoreturn.h>

_Static_assert(__bool_true_false_are_defined == 1, "stdbool feature macro");

static int sum(int n, ...) {
    va_list ap;
    va_start(ap, n);
    int s = 0;
    for (int i = 0; i < n; i++) s += va_arg(ap, int);
    va_end(ap);
    return s;
}

#ifdef nullptr_t
#error nullptr_t is a C23 <stddef.h> name
#endif
#ifdef unreachable
#error unreachable is a C23 <stddef.h> name
#endif

struct S {
    char c;
    int i;
};

int main(void) {
    bool b = true;
    if (!b || false) return 1;
    alignas(8) char buf[8];
    if (alignof(char[8]) != 8) return 2;
    if (sizeof(buf) != 8 || alignof(int) != 4) return 3;
    if (offsetof(struct S, i) != 4) return 4;
    if (INT16_MIN != -32768 || UINT32_MAX != 4294967295U) return 5;
    if (LONG_MAX != 9223372036854775807L || CHAR_BIT != 8) return 6;
    if (DBL_MANT_DIG != 53 || FLT_MIN_EXP != -125) return 7;
    if (sum(3, 4, 5, 6) != 15) return 8;
    if (NULL != 0) return 9;
    return 0;
}
