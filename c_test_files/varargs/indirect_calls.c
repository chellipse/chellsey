/* Variadic calls through function pointers: the call site promotes the
   variadic arguments and sets `%al` for the vector registers it used, so the
   target cannot ride in `rax`. */

int printf(const char *fmt, ...);
int snprintf(char *buf, unsigned long n, const char *fmt, ...);

int fixed_then_rest(int a, ...) {
    return a + 1;
}

int main(void) {
    int (*pf)(const char *, ...) = printf;
    int (*psn)(char *, unsigned long, const char *, ...) = &snprintf;
    int (*pr)(int, ...) = fixed_then_rest;

    /* nine doubles: eight in xmm0-7, one on the stack, %al = 8 */
    pf("%g %g %g %g %g %g %g %g %g %d\n", 0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5f, 'z');

    char buf[32];
    if (psn(buf, sizeof buf, "%d:%g", -3, 0.25) != 7)
        return 1;
    pf("%s %Lg\n", buf, 1.5L);

    if (pr(41) != 42 || (*pr)(1, 2.0, 3) != 2)
        return 2;
    return 0;
}
