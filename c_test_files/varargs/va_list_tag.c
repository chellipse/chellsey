// std: gnu17
// Designating and accessing a `__va_list_tag` object (the element of
// a `__builtin_va_list`): its address, its fields by name, and a
// whole-tag copy. Braced initialization of a bare tag stays TBD.

#include <stdarg.h>

static int designates(int n, ...) {
    __builtin_va_list ap;
    __builtin_va_start(ap, n);
    void *p = &ap[0];
    int r = p != 0 && ap[0].gp_offset == ap[0].gp_offset;
    __builtin_va_end(ap);
    return r;
}

static int fields(int n, ...) {
    va_list ap;
    va_start(ap, n);
    __typeof__(ap[0]) copy = ap[0];
    if (copy.gp_offset != ap[0].gp_offset) return 2;
    unsigned saved = ap[0].gp_offset;
    ap[0].gp_offset = 24;
    if (ap[0].gp_offset != 24) return 2;
    ap[0].gp_offset = saved;
    int a = va_arg(ap, int);
    va_end(ap);
    return a == 42 ? 0 : 3;
}

int main(void) {
    if (!designates(1, 42)) return 1;
    return fields(1, 42);
}
