// std: c17
// `_Atomic` corners checked against gcc -std=c17 -pedantic-errors: qualifier
// combinations, `_Generic` (lvalue conversion drops `_Atomic`), atomic
// parameters, arrays of atomics via a typedef, ATOMIC_VAR_INIT,
// atomic_init, kill_dependency, every 7.17.6 typedef name, the
// ATOMIC_*_LOCK_FREE macros, memory_order values, the atomic_flag
// functions, and compound assignment on atomic float, double, _Bool,
// pointer and integer objects.
#include <stdatomic.h>
#include <stddef.h>
#include <stdio.h>

typedef _Atomic int AI;
AI arr[3];
typedef atomic_int AI3[3];
AI3 arr2;

const _Atomic int ca = 5;
volatile _Atomic int va;
_Atomic const volatile int cva;
_Atomic(int) *restrict rp;
_Atomic int *const cp = (_Atomic int *)&va;

// (no `_Atomic` return type: clang keeps the qualifier on the call's value
// and then rejects using it)
static int f_ret(_Atomic int x) {
    x += 1;
    return x;
}
static int ga(void) {
    _Atomic int y = 0;
    return _Generic(y, int: 1, default: 0);
}
static int gp(void) {
    _Atomic int y = 0;
    return _Generic(&y, int *: 1, _Atomic int *: 2, default: 0);
}

#define SZ4(a, b, c, d) (sizeof(a) + sizeof(b) + sizeof(c) + sizeof(d))

int main(void) {
    printf("%d %d %d\n", f_ret(1), ga(), gp());
    atomic_int ai = ATOMIC_VAR_INIT(3);
    atomic_init(&ai, 4);
    printf("%d\n", kill_dependency(atomic_load(&ai)));
    printf("%d %d %d %d %d %d\n", memory_order_relaxed, memory_order_consume,
           memory_order_acquire, memory_order_release, memory_order_acq_rel,
           memory_order_seq_cst);
    printf("%d %d %d %d %d %d %d %d %d %d\n", ATOMIC_BOOL_LOCK_FREE, ATOMIC_CHAR_LOCK_FREE,
           ATOMIC_CHAR16_T_LOCK_FREE, ATOMIC_CHAR32_T_LOCK_FREE, ATOMIC_WCHAR_T_LOCK_FREE,
           ATOMIC_SHORT_LOCK_FREE, ATOMIC_INT_LOCK_FREE, ATOMIC_LONG_LOCK_FREE,
           ATOMIC_LLONG_LOCK_FREE, ATOMIC_POINTER_LOCK_FREE);
    printf("%zu %zu %zu %zu\n", SZ4(atomic_bool, atomic_char, atomic_schar, atomic_uchar),
           SZ4(atomic_short, atomic_ushort, atomic_int, atomic_uint),
           SZ4(atomic_long, atomic_ulong, atomic_llong, atomic_ullong),
           SZ4(atomic_char16_t, atomic_char32_t, atomic_wchar_t, atomic_size_t));
    printf("%zu %zu %zu %zu\n",
           SZ4(atomic_int_least8_t, atomic_uint_least8_t, atomic_int_least16_t,
               atomic_uint_least16_t),
           SZ4(atomic_int_least32_t, atomic_uint_least32_t, atomic_int_least64_t,
               atomic_uint_least64_t),
           SZ4(atomic_int_fast8_t, atomic_uint_fast8_t, atomic_int_fast64_t,
               atomic_uint_fast64_t),
           SZ4(atomic_intptr_t, atomic_uintptr_t, atomic_intmax_t, atomic_uintmax_t));
    printf("%zu %zu %zu\n", sizeof(atomic_ptrdiff_t),
           sizeof(atomic_int_fast16_t) + sizeof(atomic_uint_fast16_t),
           sizeof(atomic_int_fast32_t) + sizeof(atomic_uint_fast32_t));

    atomic_flag fl = ATOMIC_FLAG_INIT;
    _Bool t1 = atomic_flag_test_and_set(&fl);
    _Bool t2 = atomic_flag_test_and_set_explicit(&fl, memory_order_relaxed);
    atomic_flag_clear(&fl);
    _Bool t3 = atomic_flag_test_and_set(&fl);
    atomic_flag_clear_explicit(&fl, memory_order_seq_cst);
    _Bool t4 = atomic_flag_test_and_set_explicit(&fl, memory_order_acq_rel);
    printf("%d %d %d %d\n", t1, t2, t3, t4);

    _Atomic float af = 1.5f;
    af += 1;
    af *= 3;
    af--;
    ++af;
    _Atomic double ad = 2.5;
    ad -= 0.5;
    ad /= 4;
    ad++;
    _Atomic _Bool ab = 0;
    // 1, as `ab = ab + 2` (6.5.16.2p3); clang 21 stores 2 unconverted and
    // reads 0, and its loop for a second update of a true `_Atomic _Bool`
    // never ends, so there is only the one
    ab += 2;
    _Bool abv = ab;
    int xs[5] = { 0 };
    _Atomic(int *) ap = xs;
    ap++;
    ap++;
    --ap;
    _Atomic long al = 10;
    al %= 4;
    al <<= 3;
    al >>= 1;
    al &= 6;
    al |= 9;
    al ^= 3;
    al *= -2;
    al /= 3;
    printf("%g %g %d %d %d %ld\n", (double)af, (double)ad, (int)abv, (int)ab, (int)(ap - xs),
           (long)al);
    printf("%d %d\n", (int)atomic_is_lock_free(&ai), (int)atomic_is_lock_free(&ad));
    atomic_signal_fence(memory_order_acquire);
    atomic_thread_fence(memory_order_release);
    _Atomic struct { int a; } st;
    (void)st;
    printf("%zu %zu %zu %zu\n", sizeof st, _Alignof(_Atomic long double), sizeof arr,
           sizeof arr2);
    return ca + va + cva - 5 + (rp != 0) + (cp == 0);
}
