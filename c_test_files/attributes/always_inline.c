/* GNU `always_inline` and `noinline`: an always_inline function is
   inlined into its callers at every level (even -O0, whatever it costs),
   including a C99 inline definition that provides no external definition
   and one consuming a caller's `va_list` with `va_arg`; a call that
   cannot be inlined (through a function pointer) falls back to an
   ordinary call. `noinline` is only checked for behaviour
   here; tests/driver.rs checks the call survives. */
#include <stdarg.h>
#include <stdio.h>

static long total;

/* C99 `inline` with no external definition anywhere: gcc -O0 still
   links this, by inlining every call. */
inline void __attribute__((always_inline))
add_int_long(va_list ap)
{
    total += va_arg(ap, int);
    total += va_arg(ap, long);
}

static inline __attribute__((always_inline)) void
add_double(va_list ap)
{
    add_int_long(ap);
    total += (long)va_arg(ap, double);
}

static long sum_mixed(int n, ...)
{
    va_list ap;
    va_start(ap, n);
    add_double(ap);
    va_end(ap);
    return total;
}

/* Far past the inliner's small-function threshold. */
static inline __attribute__((__always_inline__)) int big(int x)
{
    int y = x;
    for (int i = 0; i < 50; i++) {
        y += i;
    }
    return y;
}

inline __attribute__((always_inline)) int plain_ai(int x) { return x - 7; }

__attribute__((noinline)) static int behind(int x) { return x * 3 + 1; }

[[gnu::always_inline]] static inline int gnu_spelled(int x) { return x + 100; }

static inline __attribute__((always_inline)) int via_ptr(int x) { return x + 5; }


int main(void)
{
    int bad = 0;
    int (*fp)(int) = via_ptr;

    total = 0;
    if (sum_mixed(3, 10, 20L, 5.0) != 35) {
        bad++;
    }
    if (big(0) != 1225 || big(1) != 1226) {
        bad++;
    }
    if (plain_ai(10) != 3 || gnu_spelled(1) != 101) {
        bad++;
    }
    if (behind(4) != 13) {
        bad++;
    }
    if (fp(10) != 15 || via_ptr(20) != 25) {
        bad++;
    }
    printf("bad=%d total=%ld\n", bad, total);
    return bad != 0;
}
