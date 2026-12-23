typedef union Addr {
    const int *i;
    const char *s;
} Addr __attribute__((__transparent_union__));

static int read_addr(int kind, Addr a)
{
    if (kind == 0) return a.i == 0;
    if (kind == 1) return *a.i;
    return a.s[0];
}

union __attribute__((transparent_union)) Number {
    long l;
    double d;
    int i;
};

static double number(int kind, union Number n)
{
    if (kind == 0) return n.l;
    if (kind == 1) return n.d;
    return n.i;
}

struct Pair { double a, b; };
union Arg { struct Pair pair; long l; } __attribute__((transparent_union));

double sum(union Arg u) { return u.pair.a + u.pair.b; }

int main(void)
{
    int n[] = { 42, 7 };
    int i = 0;
    int (*fp)(int, Addr) = read_addr;
    if (fp(1, &n[i++]) != 42 || i != 1) return 1;
    if (read_addr(2, "abc") != 'a') return 2;
    if (!fp(0, 0) || !fp(0, (void *)0)) return 3;
    if (fp(1, (Addr){ .i = n + 1 }) != 7) return 4;
    if (number(0, 42L) != 42 || number(1, 3.5) != 3.5) return 5;
    if (number(2, -5) != -5) return 6;
    if (sum((struct Pair){ 1.5, 2.25 }) != 3.75) return 7;
    return 0;
}
