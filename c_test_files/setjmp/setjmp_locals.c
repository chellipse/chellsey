#define _POSIX_C_SOURCE 200809L
#include <setjmp.h>

static void resume(jmp_buf *env, int a, int b)
{
    if (a + b >= 0)
        longjmp(*env, 1);
}

static int plain(int input)
{
    jmp_buf env;
    volatile int changed = 2;
    int unchanged = input + 5;
    if (setjmp(env) == 0) {
        changed += unchanged;
        resume(&env, input * 2, input * 3);
        return -1;
    }
    return changed + unchanged;
}

static int signals(int input)
{
    sigjmp_buf env;
    volatile int changed = 7;
    int unchanged = input * 2;
    if (sigsetjmp(env, 1) == 0) {
        changed += unchanged;
        siglongjmp(env, 1);
    }
    return changed + unchanged;
}

// Exercise a temporary used only on the second-return arm with chellsey's
// left-to-right expression lowering.
#ifndef __STRICT_ANSI__
static int temporary(int input)
{
    jmp_buf env;
    return (input + 42) + ({
        if (!setjmp(env)) {
            resume(&env, input * 2, input * 3);
            return -1;
        }
        100;
    });
}
#endif

int main(void)
{
    if (plain(3) != 18 || signals(3) != 19)
        return 1;
#ifndef __STRICT_ANSI__
    if (temporary(3) != 145)
        return 2;
#endif
    return 0;
}
