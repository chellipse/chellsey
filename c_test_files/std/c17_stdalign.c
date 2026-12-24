// flags: -std=c17
// Pre-C23 bundled headers: <stdalign.h> defines alignas/alignof and
// __alignas_is_defined/__alignof_is_defined; C23-only macros stay absent.
#include <limits.h>
#include <stdint.h>
#include <stddef.h>
#include <stdarg.h>
#include <float.h>
#include <stdalign.h>
#include <tgmath.h>
#include <stdio.h>

#if !defined(alignas) || !defined(alignof)
#error alignas/alignof macros missing in C17
#endif
#if __alignas_is_defined != 1 || __alignof_is_defined != 1
#error __align*_is_defined macros missing in C17
#endif
#if defined(__alignas_defined) || defined(__alignof_defined)
#error misspelled __align*_defined macros must not be defined
#endif
#if defined(__STDC_VERSION_LIMITS_H__) || defined(__STDC_VERSION_STDINT_H__) \
    || defined(__STDC_VERSION_STDDEF_H__) || defined(__STDC_VERSION_STDARG_H__) \
    || defined(__STDC_VERSION_FLOAT_H__) || defined(__STDC_VERSION_TGMATH_H__)
#error C23 header version macros must not be defined in C17
#endif
#if defined(BOOL_WIDTH) || defined(INT_WIDTH) || defined(INT8_WIDTH) || defined(FLT_SNAN)
#error C23 width/SNAN macros must not be defined in C17
#endif

int main(void) {
    alignas(16) int x = 7;
    printf("%zu %d\n", alignof(int), x);
    return 0;
}
