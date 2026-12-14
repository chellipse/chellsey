/* Calls through function pointers (N3220 6.5.2.2): `fp(x)`, `(*fp)(x)`,
   `(**f)(x)`, `(&f)(x)`, callees chosen by `?:`, returned from calls, read
   from arrays and through pointers to pointers; callbacks passed to our
   functions and to libc (`qsort`/`bsearch` call back into this file); narrow
   arguments and returns normalized across the indirect boundary; arguments
   passed on the stack; `void` indirect calls. The result is a bitmask of
   failed checks. */
void qsort(void *, unsigned long, unsigned long, int (*)(const void *, const void *));
void *bsearch(const void *, const void *, unsigned long, unsigned long,
              int (*)(const void *, const void *));
int abs(int);
long labs(long);

int add(int a, int b) { return a + b; }
int sub(int a, int b) { return a - b; }
int mul(int a, int b) { return a * b; }

int apply(int (*op)(int, int), int a, int b) { return op(a, b); }
int apply_fn(int op(int, int), int a, int b) { return (*op)(a, b); }

int (*pick(char which))(int, int) {
    return which == '+' ? add : which == '-' ? sub : mul;
}

int cmp_int(const void *a, const void *b) {
    int x = *(const int *)a, y = *(const int *)b;
    return (x > y) - (x < y);
}

signed char wrap_char(signed char c) { return (signed char)(c + 1); }
unsigned short widen(unsigned char c, short s, bool b) { return (unsigned short)(c + s + b); }

/* nine parameters: three are passed on the stack */
long nine(long a, int b, short c, signed char d, long e, int f, long g, unsigned char h, int i) {
    return a + b + c + d + e + f + g + h * 1000 + i * 10000;
}

void bump(int *counter, int by) { *counter += by; }

int fact(int (*self)(void *, int), int n);
int fact_step(void *self, int n) {
    return n <= 1 ? 1 : n * fact((int (*)(void *, int))self, n - 1);
}
int fact(int (*self)(void *, int), int n) { return self((void *)self, n); }

/* a function pointer passed as the seventh argument, on the stack */
int seventh(int a, int b, int c, int d, int e, int f, int (*g)(int)) {
    return g(a + b + c + d + e + f);
}

int main(void) {
    int fails = 0;

    int (*fp)(int, int) = add;
    if (fp(2, 3) != 5 || (*fp)(2, 3) != 5 || (**add)(2, 3) != 5 || (&add)(2, 3) != 5)
        fails |= 1;
    if (apply(sub, 9, 4) != 5 || apply_fn(mul, 6, 7) != 42 || apply(&mul, -3, 3) != -9)
        fails |= 2;
    if (pick('+')(10, 5) != 15 || pick('-')(10, 5) != 5 || pick('*')(10, 5) != 50)
        fails |= 4;
    if ((fails ? sub : add)(1, 1) != 2)
        fails |= 8;

    int (*table[3])(int, int);
    table[0] = add;
    table[1] = sub;
    table[2] = mul;
    int acc = 0;
    for (int i = 0; i < 3; i++)
        acc = acc * 100 + table[i](8, 2);
    int (**pp)(int, int) = &table[2];
    if (acc != 100616 || (*pp)(4, 4) != 16 || (*--pp)(4, 4) != 0)
        fails |= 16;

    int xs[8];
    xs[0] = 5; xs[1] = -2; xs[2] = 9; xs[3] = 0; xs[4] = 7; xs[5] = -8; xs[6] = 3; xs[7] = 1;
    qsort(xs, 8, sizeof xs[0], cmp_int);
    for (int i = 1; i < 8; i++)
        if (xs[i - 1] > xs[i])
            fails |= 32;
    int key = 7;
    int *hit = bsearch(&key, xs, 8, sizeof xs[0], cmp_int);
    if (!hit || *hit != 7 || hit - xs != 6)
        fails |= 64;

    signed char (*wc)(signed char) = wrap_char;
    unsigned short (*wd)(unsigned char, short, bool) = widen;
    int (*ab)(int) = abs;
    long (*lab)(long) = labs;
    if (wc(127) != -128 || wd(255, -1, 1) != 255 || ab(-4) != 4 || lab(-5000000000) != 5000000000)
        fails |= 128;

    long (*n9)(long, int, short, signed char, long, int, long, unsigned char, int) = nine;
    if (n9(1, 2, 3, -4, 5, 6, 7, 200, -3) != 1 + 2 + 3 - 4 + 5 + 6 + 7 + 200000 - 30000)
        fails |= 256;
    if (seventh(1, 2, 3, 4, 5, 6, ab) != 21 || seventh(-1, -2, -3, -4, -5, -6, abs) != 21)
        fails |= 512;

    int counter = 0;
    void (*b)(int *, int) = bump;
    b(&counter, 3);
    (*b)(&counter, 4);
    (void)(b ? b : bump)(&counter, 5);
    if (counter != 12)
        fails |= 1024;

    if (fact(fact_step, 6) != 720)
        fails |= 2048;
    return fails;
}
