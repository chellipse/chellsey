/* Structures and unions through typedef names: a tag and a typedef of the
   same name, untagged structs named only by a typedef, a self-referential
   struct declared through its typedef before its definition, typedef'd
   members, parameters and returns (by value), qualified typedef'd structs,
   and a member named like a typedef, which leaves the typedef visible
   outside the struct. Also an `inline` function returning a struct. */
typedef struct S S;
struct S {
    int a;
    long b;
};

typedef struct {
    int x, y;
} P;

typedef struct node node;
struct node {
    int val;
    node *next;
};

typedef int T;
typedef union {
    T T;
    unsigned char bytes[4];
} U;

typedef struct {
    P lo, hi;
    T area;
} Rect;

typedef double D;
typedef struct {
    D re, im;
} Complex;

P make_p(T x, T y) {
    P p;
    p.x = x;
    p.y = y;
    return p;
}

Rect make_rect(P lo, P hi) {
    Rect r;
    r.lo = lo;
    r.hi = hi;
    r.area = (hi.x - lo.x) * (hi.y - lo.y);
    return r;
}

S make_s(int a) {
    S s;
    s.a = a;
    s.b = a * 2L;
    return s;
}

inline struct S twice(struct S s) {
    s.a *= 2;
    s.b *= 2;
    return s;
}
extern struct S twice(struct S s);

Complex mul(Complex a, Complex b) {
    Complex r;
    r.re = a.re * b.re - a.im * b.im;
    r.im = a.re * b.im + a.im * b.re;
    return r;
}

int sum(const node *n) {
    T total = 0;
    for (; n; n = n->next)
        total += n->val;
    return total;
}

int main(void) {
    S s = twice(make_s(5));
    if (s.a != 10 || s.b != 20)
        return 1;

    Rect r = make_rect(make_p(1, 2), make_p(4, 6));
    if (r.area != 12 || r.hi.y != 6)
        return 2;

    node c, b, a;
    a.val = 1;
    a.next = &b;
    b.val = 2;
    b.next = &c;
    c.val = 3;
    c.next = 0;
    if (sum(&a) != 6)
        return 3;

    U u;
    u.T = 0x01020304;
    T still_a_type = u.bytes[0];
    if (still_a_type != 4)
        return 4;

    const P cp = make_p(7, 8);
    const P *pp = &cp;
    if (pp->x + cp.y != 15)
        return 5;

    {
        // after a struct specifier, a typedef name is the declarator's name
        struct S T;
        T.a = 3;
        if (T.a != 3)
            return 7;
    }
    T after_block = 1;

    Complex i;
    i.re = 0;
    i.im = 1;
    Complex m = mul(i, i);
    if (m.re != -1.0 || m.im != 0.0)
        return 6;

    return (int)sizeof(S) + (int)sizeof(P) + (int)sizeof(U) + (int)sizeof(Rect) + after_block;
}
