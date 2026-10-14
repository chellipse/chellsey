// ME-8 batch 3: element accesses use the element's own width — a narrow
// store must not clobber its neighbours, and narrow loads extend by the
// element's signedness. Returns 20.

int main(void) {
    char c[4];
    c[0] = 1; c[1] = 2; c[2] = 3; c[3] = 4;
    c[1] = -1;
    if (c[0] != 1 || c[1] != -1 || c[2] != 3) return 1;

    unsigned char u[3];
    u[0] = 0; u[1] = 255; u[2] = 0;
    u[1] += 2; // wraps to 1 without carrying into u[2]
    if (u[1] != 1 || u[2] != 0 || u[0] != 0) return 2;
    u[1] = 200;
    if (u[1] + u[1] != 400) return 3; // zero-extended, not -56

    short s[3];
    s[0] = 7; s[1] = -300; s[2] = 7;
    if (s[1] * 2 != -600 || s[0] != 7 || s[2] != 7) return 4;

    long l[2];
    l[0] = 4000000000; l[1] = -1;
    if (l[0] + 1 != 4000000001 || l[1] != -1) return 5;

    bool b[2];
    b[0] = 5; b[1] = 0; // converts to 1 / 0
    if (b[0] != 1 || b[1] != 0) return 6;

    // arrays of pointers: each element is an 8-byte pointer object
    int x = 3;
    int y = 9;
    int *ps[2];
    ps[0] = &x;
    ps[1] = &y;
    *ps[1] += 1;
    if (y != 10 || *ps[0] != 3) return 7;

    return c[3] + u[1] - 192 + b[0] - 1 + y - 2;
}
