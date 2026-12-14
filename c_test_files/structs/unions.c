/* Unions: all members at offset 0, type punning between members (well
   defined in C, N3220 6.5.3.4 footnote), and unions inside structs. */
union word {
    unsigned int u;
    int i;
    unsigned char bytes[4];
    unsigned short halves[2];
};

struct tagged {
    int kind;
    union {
        long l;
        int i;
        char c;
    } v;
};

int value(struct tagged *t) {
    switch (t->kind) {
    case 0:
        return (int)t->v.l;
    case 1:
        return t->v.i;
    default:
        return t->v.c;
    }
}

int main(void) {
    union word w;
    w.i = -2;
    if (w.u != 0xfffffffeu)
        return 1;
    w.u = 0x11223344u;
    if (w.bytes[0] != 0x44 || w.bytes[3] != 0x11)
        return 2;
    if (w.halves[1] != 0x1122)
        return 3;
    w.bytes[1] = 0;
    if (w.u != 0x11220044u)
        return 4;

    struct tagged ts[3];
    ts[0].kind = 0;
    ts[0].v.l = 40;
    ts[1].kind = 1;
    ts[1].v.i = 41;
    ts[2].kind = 2;
    ts[2].v.c = 42;
    int total = 0;
    for (int i = 0; i < 3; i++)
        total += value(&ts[i]);
    union word copy = w;
    return total - 123 + (copy.u == w.u) + (int)sizeof(struct tagged);
}
