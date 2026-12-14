/* SysV x86-64 layout: member alignment, interior and trailing padding,
   union sizes, nested records, and `__builtin_offsetof` (what <stddef.h>'s
   `offsetof` expands to). */
struct a {
    char c;
    int i;
};
struct b {
    char c;
    long l;
    short s;
};
struct c {
    short s;
    char c;
};
struct d {
    char c[3];
};
struct e {
    struct b b;
    char tail;
};
union u {
    char c;
    int i;
    long l;
    char big[13];
};
struct f {
    char c;
    union u u;
    int arr[3];
};

static_assert(sizeof(struct a) == 8 && _Alignof(struct a) == 4);
static_assert(sizeof(struct b) == 24 && _Alignof(struct b) == 8);
static_assert(sizeof(struct c) == 4 && _Alignof(struct c) == 2);
static_assert(sizeof(struct d) == 3 && _Alignof(struct d) == 1);
static_assert(sizeof(struct e) == 32);
static_assert(sizeof(union u) == 16 && _Alignof(union u) == 8);
static_assert(sizeof(struct f) == 40);
static_assert(__builtin_offsetof(struct a, i) == 4);
static_assert(__builtin_offsetof(struct b, s) == 16);
static_assert(__builtin_offsetof(struct e, tail) == 24);
static_assert(__builtin_offsetof(struct e, b.l) == 8);
static_assert(__builtin_offsetof(struct f, u) == 8);
static_assert(__builtin_offsetof(struct f, arr[2]) == 32);
static_assert(__builtin_offsetof(union u, big[5]) == 5);

int main(void) {
    struct f f;
    struct b bs[3];
    int sizes = sizeof f + sizeof f.u + sizeof f.arr + sizeof bs + sizeof bs[1].s;
    char *base = (char *)&f;
    if ((char *)&f.arr[1] - base != 28)
        return 1;
    if ((char *)&bs[2] - (char *)&bs[0] != 48)
        return 2;
    return sizes;
}
