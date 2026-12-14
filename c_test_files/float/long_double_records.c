/* long double composed with the rest of the language: typedef names,
   structure and union members (16-byte size and alignment, padding before
   them), brace initializers for arrays and records (designated and
   zero-filled), records passed and returned by value (a lone long double
   returns in st(0), anything else beside one makes the record MEMORY),
   and calls through function pointers. */

typedef long double ld;
struct lone { long double x; };
struct tagged { char c; long double x; int i; };
union lu { long double x; int i; };
struct nest { struct lone in; };

struct lone mk_lone(ld v) {
    struct lone s = {v};
    return s;
}
struct tagged mk_tagged(char c, ld x, int i) {
    struct tagged t = {c, x, i};
    return t;
}
union lu mk_lu(ld v) {
    union lu u;
    u.x = v;
    return u;
}
struct nest mk_nest(ld v) {
    struct nest n = {{v}};
    return n;
}
ld get_lone(struct lone s) { return s.x; }
ld sum_tagged(int a, struct tagged t, ld y) { return t.x + t.c + t.i + a + y; }
ld twice(ld x) { return 2 * x; }
ld apply(ld (*f)(ld), ld x) { return f(x); }

int main(void) {
    ld a[] = {1, 2.5L, 0x1p-63L};
    if (sizeof a != 48 || a[0] != 1 || a[1] != 2.5L || a[2] != 0x1p-63L) return 1;
    ld z[4] = {[2] = 3.0L};
    if (z[0] != 0 || z[1] != 0 || z[2] != 3 || z[3] != 0) return 2;
    double d = 0.1;
    ld conv[2] = {d, 7u};
    if (conv[0] != (ld)d || conv[1] != 7) return 3;

    struct tagged t = {'a', 1.0L + 0x1p-63L, 7};
    if (sizeof t != 48 || _Alignof(struct tagged) != 16) return 10;
    if ((char *)&t.x - (char *)&t != 16 || t.x != 1.0L + 0x1p-63L || t.i != 7) return 11;
    if (sizeof(union lu) != 16 || sizeof(struct nest) != 16) return 12;
    struct tagged arr[2] = {{1, 2.0L, 3}, {.x = 5.0L}};
    if (arr[1].x != 5.0L || arr[1].c != 0 || arr[1].i != 0 || arr[0].i != 3) return 13;
    struct tagged *p = &arr[0];
    p->x *= 0.5L;
    if (arr[0].x != 1.0L) return 14;

    struct lone s = mk_lone(1.0L + 0x1p-62L);
    if (s.x != 1.0L + 0x1p-62L || get_lone(s) != s.x) return 20;
    struct lone c = s;
    c.x += 1;
    if (c.x != 2.0L + 0x1p-62L || s.x != 1.0L + 0x1p-62L) return 21;
    struct tagged q = mk_tagged('b', -0.5L, 3);
    if (q.c != 'b' || q.x != -0.5L || q.i != 3) return 22;
    if (sum_tagged(1, q, 0x1p-60L) != 'b' + 3 + 1 - 0.5L + 0x1p-60L) return 23;
    if (mk_lu(4.25L).x != 4.25L || mk_nest(-1.0L).in.x != -1.0L) return 24;

    ld (*fp)(ld) = twice;
    if (fp(1.5L) != 3.0L || (*fp)(0.25L) != 0.5L) return 30;
    if (apply(twice, 0x1p-63L) != 0x1p-62L || apply(&twice, 2) != 4) return 31;
    return 0;
}
