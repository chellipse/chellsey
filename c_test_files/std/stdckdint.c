// std: c23
// <stdckdint.h>: checked arithmetic reports overflow without
// storing a wrapped result through the pointer the builtin writes.
#include <limits.h>
#include <stdckdint.h>
#include <stdio.h>

int main(void) {
    int s = 40;
    int ov = ckd_add(&s, s, 2);
    int sub = 0;
    ov += ckd_sub(&sub, 1, 2);
    unsigned u = UINT_MAX;
    int ov2 = ckd_add(&u, u, 1);
    (void)ov2;
    printf("%d %d %d %u %d\n", s, sub, ov, u, __STDC_VERSION_STDCKDINT_H__ == 202311L);
    return s == 42 && ov == 0 && sub == -1 && u == UINT_MAX ? 0 : 1;
}
