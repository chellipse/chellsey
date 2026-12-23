// std: gnu17
// Correctly-typed uses of format/format_arg-attributed functions
// (mismatches warn; see tests/driver.rs), through a function pointer
// and a translation wrapper.
#include <stdio.h>
#include <string.h>

__attribute__((format(printf, 1, 2))) static int myprintf(const char *fmt, ...) {
    (void)fmt;
    return 7;
}

__attribute__((format_arg(1))) static const char *tr(const char *s) { return s; }

int main(void) {
    __attribute__((format(printf, 1, 2))) int (*fp)(const char *fmt, ...) = myprintf;
    char buf[32];
    int n = fp("%d-%s", 42, "x");
    int m = myprintf(tr("%d"), 3);
    int k = printf("%s %d %lld %c\n", "ok", 1, 2LL, 'z');
    if (n != 7 || m != 7 || k != 9) return 1;
    if (strcmp(tr("abc"), "abc") != 0) return 2;
    return 0;
}
