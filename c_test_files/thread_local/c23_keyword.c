// std: c23
// C23 `thread_local` keyword (without <threads.h>) at file and block scope.

thread_local int tl_a = 12;
static thread_local int tl_b = 34;
thread_local static int tl_c;
extern thread_local int tl_a;
thread_local extern int tl_b;

static int inc(void) {
    static thread_local int n = 5;
    thread_local static int z;
    n += 1;
    z += 2;
    return n + z;
}

int main(void) {
    extern thread_local int tl_a;
    if (tl_a != 12 || tl_b != 34 || tl_c != 0) return 1;
    if (inc() != 8) return 2;
    if (inc() != 11) return 3;
    return 0;
}
