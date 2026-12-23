// std: c23
// Objects of type `nullptr_t`: locals, statics, parameters, returns,
// and arrays, initialized from nullptr/NULL/0 and compared as such.
#include <stddef.h>
#include <stdio.h>

static nullptr_t gstatic;
static nullptr_t gf(void) { return nullptr; }
static int fp(nullptr_t p) { return p == nullptr; }

int main(void) {
    nullptr_t a = nullptr;
    nullptr_t b = NULL;
    nullptr_t c = 0;
    nullptr_t arr[2] = {nullptr, nullptr};
    void *p = a;
    int r = (a == nullptr) + (b == 0) + (c == NULL) + (gstatic == nullptr)
        + (gf() == nullptr) + fp(nullptr) + (p == nullptr)
        + (sizeof(nullptr_t) == sizeof(void *)) + (sizeof(arr) == 2 * sizeof(nullptr_t));
    printf("%d\n", r);
    return r == 9 ? 0 : 1;
}
