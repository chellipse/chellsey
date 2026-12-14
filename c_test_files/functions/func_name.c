// std: c17
// 6.4.2.2: `__func__` behaves as `static const char __func__[]` holding
// the enclosing function's name; gcc's `__FUNCTION__` and
// `__PRETTY_FUNCTION__` name the same string in C.
#include <assert.h>

int printf(const char *, ...);
int strcmp(const char *, const char *);

const char *helper(void) { return __func__; }

static int probe(void) {
    assert(strcmp(__func__, "probe") == 0);
    return (int)sizeof(__func__);
}

int size_only(void) { return (int)sizeof(__func__) + (int)sizeof(__func__[0]); }

int kr_name(a) int a; { return a == 3 && strcmp(__func__, "kr_name") == 0; }

int main(void) {
    const char *p = __func__;
    printf("%s %s %s %zu %d %d\n", p, __FUNCTION__, __PRETTY_FUNCTION__,
           sizeof(__func__), probe(), size_only());
    {
        const char *q = __func__;
        printf("%s %d %d %d\n", q, __func__ == p, helper() != p,
               __func__ == "main");
    }
    static const char *sp = __func__;
    printf("%s %d %d %d %d %d\n", sp, strcmp(sp, "main"),
           _Generic(__func__, const char *: 1, default: 2),
           _Generic(__func__, char *: 1, default: 2),
           (int)sizeof(&__func__), __func__[4]);
    printf("%d\n", kr_name(3));
    return strcmp(__func__, "main");
}
