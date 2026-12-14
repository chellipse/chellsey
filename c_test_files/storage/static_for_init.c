/* `static` and `extern` objects in a `for` declaration: C23 dropped C17
   6.8.5p3's `auto`/`register`-only rule, and earlier modes accept them as
   gcc and clang do without -pedantic. A `static` one is initialized once,
   so re-entering the loop does not reset it; an `extern` one names the
   file-scope object. */
int total = 100;

int loop(void) {
    int c = 0;
    for (static int runs = 0; runs < 4; runs++)
        c++;
    return c;
}

int main(void) {
    int first = loop();  /* 4 */
    int second = loop(); /* 0: `runs` stays 4 */
    for (extern int total; total < 103; total++)
        first++;
    return first + second + total; /* 7 + 0 + 103 = 110 */
}
