/* Structure assignment copies the whole object: from locals, through
   pointers, array elements, chained assignment, `?:`, the comma operator,
   and initialization from another structure. */
struct big {
    long a;
    int b[7];
    char c;
};

struct small {
    char x;
    char y;
};

int check(struct big *p, long a, int b6, char c) {
    return p->a == a && p->b[6] == b6 && p->c == c;
}

int main(void) {
    struct big x;
    x.a = 1;
    for (int i = 0; i < 7; i++)
        x.b[i] = i * 10;
    x.c = 'x';

    struct big y = x;
    y.a = 2;
    y.b[6] = 66;
    if (!check(&x, 1, 60, 'x') || !check(&y, 2, 66, 'x'))
        return 1;

    struct big z;
    struct big w;
    z = w = y;
    if (!check(&z, 2, 66, 'x') || !check(&w, 2, 66, 'x'))
        return 2;

    struct big arr[3];
    arr[0] = x;
    arr[2] = arr[0];
    struct big *p = &arr[1];
    *p = y;
    if (!check(&arr[2], 1, 60, 'x') || !check(&arr[1], 2, 66, 'x'))
        return 3;

    int flag = 0;
    z = flag ? x : y;
    w = (flag++, x);
    if (!check(&z, 2, 66, 'x') || !check(&w, 1, 60, 'x') || flag != 1)
        return 4;

    long got = (z = x).a + (flag ? x : y).b[6];
    if (got != 61)
        return 5;

    struct small s;
    s.x = 1;
    s.y = 2;
    struct small t = s;
    s = s;
    t.y = 3;
    x = x;
    return s.x + s.y * 10 + t.y * 100 + (x.c == 'x');
}
