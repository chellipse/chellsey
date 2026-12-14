/* Function pointers as values, without calling through them: designator
   decay, `&f`, `*f`, `**f` (N3220 6.3.2.1p4, 6.5.4.2), null function
   pointers, casts between function pointer types and through `void *` (a
   GNU extension gcc accepts by default), equality, locals, parameters of
   function type (adjusted to pointers, 6.7.7.4p8), returns, arrays, and
   pointers to function pointers. The result is a bitmask of failed checks. */
int puts(const char *);
int abs(int);

int one(void) { return 1; }
int two(void) { return 2; }
int ident(int x) { return x; }
int neg(int x) { return -x; }

/* `int op(int)` is adjusted to `int (*op)(int)` */
int is_ident(int op(int)) { return op == ident; }
int is_neg(int (*op)(int)) { return op == &neg; }

int (*choose(int which))(int) {
    if (which == 0)
        return 0;
    return which > 0 ? ident : neg;
}

int (**slot(int (**table)(int), int i))(int) { return table + i; }

int main(void) {
    int fails = 0;

    int (*p)(void) = one;
    int (*q)(void) = &one;
    int (*r)(void) = *one;
    int (*s)(void) = **&one;
    if (!(p == q && q == r && r == s))
        fails |= 1;
    if (p == two || two == p)
        fails |= 2;

    /* null function pointers: constant `0`, `(void *)0`, and `nullptr` */
    int (*n0)(int) = 0;
    int (*n1)(int) = (void *)0;
    int (*n2)(int) = nullptr;
    if (n0 != 0 || n1 != n2 || n0 || !(!n2))
        fails |= 4;
    if (choose(0) != 0 || choose(1) != ident || choose(-1) != neg)
        fails |= 8;

    /* a cast to another function pointer type and back compares equal */
    long (*as_long)(void) = (long (*)(void))one;
    if ((int (*)(void))as_long != one)
        fails |= 16;
    /* through `void *` and to an integer (both GNU C) */
    void *v = (void *)ident;
    int (*back)(int) = v;
    if (back != ident || (unsigned long)back != (unsigned long)ident)
        fails |= 32;
    /* the address of a libc function: it is defined in another object */
    void *lib = (void *)puts;
    if ((int (*)(const char *))lib != puts || (int (*)(int))abs == ident)
        fails |= 64;

    if (!is_ident(ident) || is_ident(neg) || !is_neg(neg) || is_neg(*ident))
        fails |= 128;

    int (*table[3])(int);
    table[0] = ident;
    table[1] = neg;
    table[2] = 0;
    int (**cursor)(int) = table;
    if (cursor[0] != ident || *(cursor + 1) != neg || cursor[2])
        fails |= 256;
    if (*slot(table, 1) != neg || slot(table, 2) != &table[2])
        fails |= 512;
    *slot(table, 2) = two == one ? neg : ident;
    if (table[2] != ident)
        fails |= 1024;

    /* assignment, conditional, comma, and `bool` conversion */
    int (*w)(int);
    w = fails ? neg : ident;
    bool set = w;
    if ((w = (0, neg)) != neg || !set)
        fails |= 2048;
    return fails;
}
