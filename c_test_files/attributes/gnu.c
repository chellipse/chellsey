__attribute__((noinline)) int a(void) { return 1; }
__attribute((always_inline)) int b(void) { return 2; }
int c(void) __attribute__((noinline));
int c(void) { return 3; }
__attribute__((const, pure)) int d(void) { return 4; }
__attribute__((warn_unused_result)) int e(void) { return 5; }
__attribute__((malloc)) int *f(void);
__attribute__((format(printf, 1, 2))) int g(void);
__attribute__((visibility("default"))) int h(void) { return 6; }
__attribute__((frobnicate(1, "x"))) int i(void) { return 7; }
__attribute__(()) int j(void) { return 8; }
__attribute__((__cold__)) int k(void) { return 9; }

int main(void)
{
    __attribute__((unused)) int x = 0;
    int y __attribute__((unused)) = 0;
    int total = a() + b() + c() + d() + e() + h() + i() + j() + k() + x + y;
    switch (total) {
    case 45:
        __attribute__((fallthrough));
    default:
        break;
    }
    if (total == 45) {
        return 0;
    }
    return 1;
}
