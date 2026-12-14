/* GNU arithmetic on `void *` (1-byte stride) and `sizeof(void)` / `_Alignof(void)` == 1. */

void noop(void) {}

int main(void) {
    int fails = 0;

    /* sizeof / alignof on void (GNU extension: 1 byte) */
    void *nv = 0;
    if (sizeof(void) != 1) fails += 1;
    if (sizeof(const void) != 1) fails += 2;
    if (sizeof(*nv) != 1) fails += 4;
    if (sizeof(noop()) != 1) fails += 8;
    if (sizeof((void)0) != 1) fails += 16;
    if (sizeof(*(1 ? nv : (int *)0)) != 1) fails += 32;
    if (_Alignof(void) != 1) fails += 64;

    /* Byte-wise pointer arithmetic on void * and const void * */
    unsigned char buf[16];
    for (int i = 0; i < 16; i++) {
        buf[i] = (unsigned char)(i * 10 + 3);
    }

    void *base = buf;
    void *p = base + 5;
    void *q = 5 + base;
    if (p != q) fails += 1;
    if (*(unsigned char *)p != 53) fails += 1;
    if (p - base != 5) fails += 1;
    if (base - p != -5) fails += 1;
    if (p - p != 0) fails += 1;

    /* Sub and compound assign */
    void *r = p - 2;
    if (*(unsigned char *)r != 33) fails += 1;
    r += 4;
    if (*(unsigned char *)r != 73) fails += 1;
    r -= 1;
    if (*(unsigned char *)r != 63) fails += 1;

    /* Prefix and postfix ++ / -- */
    void *old = r++;
    if (old - base != 6 || r - base != 7) fails += 1;
    void *cur = ++r;
    if (cur - base != 8 || r - base != 8) fails += 1;
    old = r--;
    if (old - base != 8 || r - base != 7) fails += 1;
    cur = --r;
    if (cur - base != 6 || r - base != 6) fails += 1;

    /* Qualified void * and mixed-qualifier subtraction */
    const void *cv = buf + 2;
    const void *cv2 = cv + 9;
    if (cv2 - base != 11) fails += 1;
    if (cv2 - cv != 9) fails += 1;
    if (*(const unsigned char *)cv2 != 113) fails += 1;

    /* Address of subscript on void * and discarded subscript */
    void *sub = &base[12];
    if (sub - base != 12) fails += 1;
    if (*(unsigned char *)sub != 123) fails += 1;
    (void)base[3];

    /* Relational comparisons */
    if (!(base < p && p > base && base <= base && p >= base)) fails += 1;

    /* ICE check: sizeof(void) is an integer constant expression */
    int one[sizeof(void)];
    if (sizeof(one) != sizeof(int)) fails += 1;

    return fails;
}
