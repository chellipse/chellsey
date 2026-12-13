// `_Static_assert` (6.7.12): at file scope and block scope, with and without
// a message, the expression must be an integer constant expression. `sizeof`
// and `alignof` are constant (6.5.4.5), as is `!nullptr`. Returns 0.

static_assert(1);
static_assert(sizeof(int) == 4, "int is 4 bytes");
_Static_assert(1 + 2 * 3 == 7);
_Static_assert('a' == 97, "char constants fold");
static_assert(_Alignof(long) == 8);

int main(void) {
    _Static_assert(1, "ok");
    static_assert(sizeof(long) == 8);
    _Static_assert(!nullptr);
    _Static_assert(0 ? 1 / 0 : 1, "the untaken arm is not evaluated");
    switch (2) {
    case 2:
        _Static_assert(sizeof(char *) == 8, "LP64");
        return 0;
    }
    return 1;
}
