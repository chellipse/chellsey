// GNU `__thread` storage-class spelling at file and block scope.

__thread int g_init = 21;
__thread int g_zero;
static __thread int s_init = 3;
static __thread int s_zero;
extern __thread int g_init;

static int step(void) {
    static __thread int acc = 100;
    acc += 5;
    return acc;
}

int main(void) {
    extern __thread int g_init;
    if (g_init != 21 || g_zero != 0 || s_init != 3 || s_zero != 0) return 1;
    if (step() != 105 || step() != 110) return 2;
    return 0;
}
