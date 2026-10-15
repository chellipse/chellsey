// `void` expressions (6.3.2.2): a cast to `void` discards a value but keeps
// its side effects; a comma operand and both arms of a `?:` may be `void`
// (only the taken arm runs); and `*v` of a `void *` evaluates the pointer
// without reading anything, while `&*v` is `v` itself. Returns 0.

void bump(int *p) {
    *p += 1;
}

void twice(int *p) {
    *p *= 2;
}

int touch(int *p) {
    *p += 10;
    return *p;
}

int main(void) {
    int x = 0;

    // casts to `void`, of values and of `void` expressions
    (void)x;
    (void)0;
    (void)touch(&x);
    (void)(x = x + 1);
    (void)x++;
    (void)bump(&x);
    (void)(void)bump(&x);
    if (x != 14) return 1;

    // `void` comma operands: discarded on the left, the whole result on the
    // right
    bump(&x), bump(&x);
    (void)(bump(&x), 0);
    int y = (bump(&x), x * 2);
    if (x != 18 || y != 36) return 2;
    for (int i = 0; i < 3; i++, bump(&x))
        ;
    if (x != 21) return 3;

    // a `void` conditional runs only the taken arm
    int a = 1;
    int b = 1;
    x > 0 ? bump(&a) : twice(&b);
    x < 0 ? bump(&a) : twice(&b);
    if (a != 2 || b != 2) return 4;
    (void)(a ? (void)touch(&a) : bump(&b));
    if (a != 12 || b != 2) return 5;
    x ? (bump(&a), twice(&a)) : (void)0;
    if (a != 26) return 6;

    // `*v` reads nothing; `&*v` is the pointer
    void *v = &x;
    *v;
    (void)*v;
    if (&*v != v) return 7;
    int *p = &*v;
    if (*p != 21) return 8;

    return 0;
}
