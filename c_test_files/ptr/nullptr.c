// `nullptr` (6.4.4.6): the predefined constant of type `nullptr_t` is a
// null pointer constant convertible to any pointer type and to `bool`, but
// to no other integer type. It compares equal to a pointer and to `0`,
// negates to 1, and takes the other arm's type in `?:`. Returns 0.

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

    // the conditional operator: `nullptr` takes the pointer arm's type
    int *r = 1 ? nullptr : q;
    int *s = 0 ? q : nullptr;
    int *t = 1 ? nullptr : nullptr;
    if (r != 0 || s != 0 || t != nullptr) return 10;
    if (*(0 ? nullptr : q) != 7) return 11;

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
