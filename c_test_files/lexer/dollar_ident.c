/* `$` is accepted in identifiers (variables, functions, labels, macros) in
   every language mode, matching gcc and clang. */
#define $MACRO 10
#define A$B(x$) ((x$) + 3)
#define CAT(a, b) a ## b

int $add$fn(int $x, int y$) {
    return $x + y$;
}

int main(void) {
    int $ = 1;
    int $a = 2;
    int b$c = 4;
    int d$ = 8;
    int total = $ + $a + b$c + d$ + $MACRO + A$B(5) + CAT(b$, c) + $add$fn(6, 7);
    goto done$label;
    total = 0;
done$label:
#ifdef $MACRO
    return total;
#else
    return 1;
#endif
}
