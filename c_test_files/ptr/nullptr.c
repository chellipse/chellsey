// flags: -std=c23
// `nullptr` (6.4.4.6): the predefined constant of type `nullptr_t` is a
// null pointer constant convertible to any pointer type and to `bool`, but
// to no other integer type. It compares equal to a pointer and to `0`,
// negates to 1, and takes the other arm's type in `?:` (or `nullptr_t`
// when both arms have type `nullptr_t`, N3220 6.5.16p6). Returns 0.

#include <stddef.h>

int *maybe(int *p) { return p == 0 ? nullptr : p; }

int is_null(int *p) { return p == nullptr; }

bool to_bool(void *p) { return p == nullptr; }

int main(void) {
    int x = 7;
    int *p = nullptr;
    int *q = &x;
    void *v = nullptr;
    long *lp = nullptr;
    if (p != 0 || p != nullptr) return 1;
    if (nullptr != q || !(nullptr == 0) || !(0 == nullptr)) return 2;
    if (nullptr != nullptr) return 3;
    if (!!nullptr) return 4;
    if (!nullptr == 0) return 5;
    p = q;
    p = nullptr;
    if (v != nullptr || lp != nullptr) return 6;
    if (is_null(nullptr) == 0 || is_null(q)) return 7;
    if (maybe(0) != nullptr || maybe(q) != q) return 8;
    if (maybe(0) != 0 || maybe(q) != &x) return 9;

    // the conditional operator: `nullptr` takes the pointer arm's type,
    // and two `nullptr_t` arms yield `nullptr_t`
    int *r = 1 ? nullptr : q;
    int *s = 0 ? q : nullptr;
    int *t = 1 ? nullptr : nullptr;
    if (r != 0 || s != 0 || t != nullptr) return 10;
    if (*(0 ? nullptr : q) != 7) return 11;
    nullptr_t np = nullptr;
    const nullptr_t cnp = nullptr;
    nullptr_t tn1 = 1 ? nullptr : nullptr;
    nullptr_t tn2 = 0 ? np : nullptr;
    nullptr_t tn3 = 1 ? nullptr : np;
    nullptr_t tn4 = 0 ? np : cnp;
    if (tn1 != nullptr || tn2 != nullptr || tn3 != nullptr || tn4 != nullptr) return 19;
    if (_Generic(1 ? nullptr : nullptr, nullptr_t: 1, void *: 2, default: 0) != 1) return 20;
    if (_Generic(0 ? np : nullptr, nullptr_t: 1, void *: 2, default: 0) != 1) return 21;
    if (_Generic(1 ? np : np, nullptr_t: 1, void *: 2, default: 0) != 1) return 22;
    if (_Generic(1 ? v : nullptr, void *: 1, nullptr_t: 2, default: 0) != 1) return 23;
    if (_Generic(1 ? q : nullptr, int *: 1, nullptr_t: 2, default: 0) != 1) return 24;
    if (_Generic(1 ? is_null : nullptr, int (*)(int *): 1, nullptr_t: 2, default: 0) != 1) return 25;

    // `bool` conversion and truth tests (6.3.1.2)
    _Bool b = nullptr;
    if (b) return 12;
    if (to_bool(nullptr) == 0 || to_bool(q)) return 13;
    if (nullptr && 1) return 14;
    if (!(nullptr || q)) return 15;

    // casts to a pointer type or `bool`, and `sizeof` (pointer-sized)
    char *dp = (char *)nullptr;
    if (dp != nullptr) return 16;
    if ((_Bool)nullptr) return 17;
    if (sizeof(nullptr) != sizeof(void *)) return 18;

    return 0;
}
