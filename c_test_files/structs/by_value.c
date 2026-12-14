/* Structures and unions passed and returned by value under the SysV
   classification: one- and two-eightbyte INTEGER records in registers
   (sizes that are not multiples of eight included), MEMORY records over 16
   bytes on the stack and returned through hidden storage, records that no
   longer fit the remaining argument registers, and by-value copies being
   independent of the caller's object. */
struct one {
    int a;
};
struct three {
    char c[3];
};
struct twelve {
    int a, b, c;
};
struct sixteen {
    long a;
    char *p;
};
struct big {
    long v[5];
};
union mix {
    long l;
    char c[12];
};

struct one make_one(int a) {
    struct one r;
    r.a = a;
    return r;
}

struct three make_three(char x) {
    struct three r;
    r.c[0] = x;
    r.c[1] = x + 1;
    r.c[2] = x + 2;
    return r;
}

struct twelve twelve_add(struct twelve x, struct twelve y) {
    x.a += y.a;
    x.b += y.b;
    x.c += y.c;
    return x;
}

struct sixteen pick(int which, struct sixteen a, struct sixteen b) {
    return which ? a : b;
}

struct big big_scale(struct big b, long k) {
    for (int i = 0; i < 5; i++)
        b.v[i] *= k;
    return b;
}

long big_sum(struct big b) {
    long s = 0;
    for (int i = 0; i < 5; i++)
        s += b.v[i];
    return s;
}

// `t` takes rdi and rsi, `x`/`w`/`v` rdx/rcx/r8; `u` needs two registers
// with only r9 left, so it goes whole on the stack and `y` still takes r9;
// `z` finds no register at all
long crowded(struct twelve t, long x, long w, long v, struct twelve u, long y, struct three z) {
    return t.a + t.c + x * 10 + u.b * 100 + y * 1000 + z.c[2] * 10000 + w - v;
}

union mix mix_of(long l) {
    union mix m;
    m.l = l;
    m.c[11] = 7;
    return m;
}

int sum_three(struct three t) {
    return t.c[0] + t.c[1] + t.c[2];
}

int main(void) {
    struct one o = make_one(41);
    if (o.a != 41 || make_one(5).a != 5)
        return 1;
    if (sum_three(make_three(10)) != 33)
        return 2;

    struct twelve p;
    p.a = 1;
    p.b = 2;
    p.c = 3;
    struct twelve q = twelve_add(p, p);
    if (q.a != 2 || q.b != 4 || q.c != 6 || p.a != 1)
        return 3;

    char text[2];
    struct sixteen s1;
    s1.a = 7;
    s1.p = &text[0];
    struct sixteen s2;
    s2.a = 9;
    s2.p = &text[1];
    if (pick(1, s1, s2).p != &text[0] || pick(0, s1, s2).a != 9)
        return 4;

    struct big b;
    for (int i = 0; i < 5; i++)
        b.v[i] = i + 1;
    struct big b3 = big_scale(b, 3);
    if (big_sum(b) != 15 || big_sum(b3) != 45 || big_sum(big_scale(b3, 2)) != 90)
        return 5;

    long c = crowded(p, 4, 6, 6, q, 5, make_three(1));
    if (c != 1 + 3 + 40 + 400 + 5000 + 30000)
        return 6;

    union mix m = mix_of(0x0102030405060708);
    if (m.c[0] != 8 || m.c[11] != 7)
        return 7;

    struct twelve chain = twelve_add(twelve_add(p, q), twelve_add(q, p));
    return chain.a + chain.b + chain.c;
}
