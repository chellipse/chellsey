/* Block-scope `static` objects (N3220 6.2.4p3): initialized once before
   program startup and persisting across calls; same-named statics in
   different functions and nested blocks are distinct objects, and a static
   may take another static's address as its initializer. */
int next_id(void) {
    static int id = 100;
    return id++;
}

int other(void) {
    static int id;
    id += 10;
    {
        static int id = 1;
        id *= 3;
        return id;
    }
}

int *shared(void) {
    static int cell = 5;
    static int *p = &cell;
    return p;
}

int main(void) {
    next_id();
    next_id();
    int a = next_id(); /* 102 */
    other();
    int b = other(); /* 9 */
    *shared() += 1;
    int c = *shared(); /* 6 */
    static const char k = 'z';
    for (int i = 0; i < 3; i++) {
        static int seen;
        seen += i;
        if (i == 2)
            c += seen; /* 3 */
    }
    /* a `static` object in a `for` declaration (C23; earlier modes accept it
       as gcc and clang do without -pedantic) */
    for (static int runs = 0; runs < 4; runs++)
        c++; /* 13 */
    return a + b + c + k - 'z'; /* 102 + 9 + 13 = 124 */
}
