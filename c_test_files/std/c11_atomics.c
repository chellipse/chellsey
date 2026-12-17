// std: c11
// ISO C11/C17 with atomics: the optional feature is present (no
// `__STDC_NO_ATOMICS__`, 6.10.8.3), so a strict-mode program may use the
// `_Atomic` qualifier and specifier and <stdatomic.h> (7.17) -- here
// operations on lock-free scalars, a pointer, a flag, and a structure
// libatomic handles.
#include <stdatomic.h>
#include <stdio.h>

#ifdef __STDC_NO_ATOMICS__
#error "atomics are implemented"
#endif

struct pair { long lo, hi; };

static _Atomic(unsigned) hits = ATOMIC_VAR_INIT(0);
static atomic_flag busy = ATOMIC_FLAG_INIT;

static unsigned bump(_Atomic unsigned *p, unsigned by) {
    return atomic_fetch_add_explicit(p, by, memory_order_relaxed);
}

static long sum(const _Atomic struct pair *p) {
    struct pair v = atomic_load(p);
    return v.lo + v.hi;
}

int main(void) {
    for (unsigned i = 1; i <= 10; i++)
        bump(&hits, i);
    atomic_thread_fence(memory_order_seq_cst);

    atomic_int n;
    atomic_init(&n, 6);
    n *= 7;
    n -= 2;
    int expect = 40;
    _Bool swapped = atomic_compare_exchange_strong(&n, &expect, 100);
    int seen = 1;
    _Bool missed = atomic_compare_exchange_strong(&n, &seen, 5);

    int arr[4] = { 1, 2, 3, 4 };
    _Atomic(int *) cursor = arr;
    // (not atomic_fetch_sub: gcc's steps a pointer by bytes, 7.17.7.5p3 by
    // elements; and clang rejects `+=` on an atomic pointer)
    cursor++;
    cursor++;
    int *was = cursor--;
    int at = *atomic_load(&cursor);

    _Bool first = atomic_flag_test_and_set(&busy);
    _Bool second = atomic_flag_test_and_set_explicit(&busy, memory_order_acquire);
    atomic_flag_clear_explicit(&busy, memory_order_release);
    _Bool third = atomic_flag_test_and_set(&busy);

    _Atomic struct pair pr;
    struct pair init = { 3, 4 };
    atomic_init(&pr, init);
    struct pair next = { 10, 20 };
    struct pair old = atomic_exchange(&pr, next);

    atomic_bool done = 0;
    done = !done;
    atomic_ullong big = 1;
    big <<= 40;
    big |= 1;

    printf("%u %d %d %d %d %d %d %d %d %d %ld %ld %d %llu\n", atomic_load(&hits), swapped,
           missed, seen, (int)n, *was, at, first, second, third, old.lo + old.hi, sum(&pr),
           (int)done, (unsigned long long)big);
    return 0;
}
