// std: gnu17
/* GNU `__has_builtin`: 1 exactly for the builtins the compiler implements,
   accepts identifier operands (macro-expanded), in `#if` lines and in
   ordinary text, and tests as defined under `defined`/`#ifdef`. */

#if !defined(__has_builtin)
#error __has_builtin must be defined
#endif
#ifndef __has_builtin
#error __has_builtin must satisfy #ifdef
#endif

#define BI __builtin_expect
#define HAS_BI(x) __has_builtin(x)

int main(void) {
    int ok = 0;

#if __has_builtin(__builtin_expect) && __has_builtin(BI) && HAS_BI(__builtin_expect)
    ok += 1;
#endif
#if __has_builtin(__builtin_va_arg) && __has_builtin(__builtin_offsetof) \
    && __has_builtin(__builtin_types_compatible_p) && __has_builtin(__builtin_choose_expr) \
    && __has_builtin(__builtin_va_start) && __has_builtin(__builtin_va_end) \
    && __has_builtin(__builtin_va_copy)
    ok += 2;
#endif
#if __has_builtin(__builtin_bswap16) && __has_builtin(__builtin_bswap64) \
    && __has_builtin(__builtin_clzll) && __has_builtin(__builtin_popcount) \
    && __has_builtin(__builtin_constant_p) && __has_builtin(__builtin_alloca)
    ok += 4;
#endif
#if __has_builtin(__builtin_add_overflow) && __has_builtin(__builtin_mul_overflow_p) \
    && __has_builtin(__builtin_sadd_overflow) && __has_builtin(__builtin_usub_overflow)
    ok += 8;
#endif
#if __has_builtin(__builtin_memcpy) && __has_builtin(__builtin_printf) \
    && __has_builtin(__builtin_fabs) && __has_builtin(__builtin_fmax) \
    && __has_builtin(__builtin_creal) && __has_builtin(__builtin_cpowl) \
    && __has_builtin(__atomic_load_n) && __has_builtin(__sync_fetch_and_add)
    ok += 16;
#endif
#if !__has_builtin(__builtin_wibble_xyz) && !__has_builtin(expect) \
    && !__has_builtin(__builtin_va_list) && !__has_builtin(__builtin_c23_va_start)
    ok += 32;
#endif
#if __has_builtin(__builtin_expect)
    ok += 64;
#endif
    /* Evaluated during ordinary macro expansion, as in gcc. */
    if (__has_builtin(__builtin_expect) == 1) ok += 128;
    if (__has_builtin(__builtin_wibble_xyz) == 0) ok += 256;

    return ok == 511 ? 0 : 1;
}
