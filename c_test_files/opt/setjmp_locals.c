/* setjmp/longjmp: after the second return from setjmp, volatile locals
   modified in between hold their last values and locals not modified
   since setjmp hold theirs (N3220 7.13.2.1p3). Optimizers must leave a
   function calling setjmp alone. */
#include <setjmp.h>

int printf(const char *, ...);

static jmp_buf env;

static void jump(int code) { longjmp(env, code); }

static int run(int limit) {
    volatile int tries = 0;
    int fixed = limit * 10;
    int code = setjmp(env);
    if (code < limit) {
        tries = tries + 1;
        jump(code + 1);
    }
    return fixed + tries * 100 + code;
}

int main(void) {
    printf("%d %d %d\n", run(0), run(1), run(4));
    return 0;
}
