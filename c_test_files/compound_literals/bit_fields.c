/* Compound literals of a structure with bit-field members, at file and
   block scope: reads, truncation, and assignment through the literal. */
struct s {
    unsigned a : 3;
    unsigned b : 5;
    int c;
};

struct s g = (struct s){.a = 5, .b = 17, .c = 9};

struct t {
    int a : 3;
    int b : 4;
};

struct t gt = (struct t){.a = 3, .b = -1};

int main(void) {
    int fails = 0;

    if (g.a != 5 || g.b != 17 || g.c != 9) fails += 1;

    struct s w = (struct s){.a = 2, .b = 3, .c = 4};
    if (w.a != 2 || w.b != 3 || w.c != 4) fails += 2;
    if ((struct s){.a = 7, .b = 1}.a != 7) fails += 4;

    (struct s){.a = 1}.a = 6;
    int x = ((struct s){.a = 1} = (struct s){.a = 3}).a;
    if (x != 3) fails += 8;

    struct s *p = &(struct s){.b = 9};
    p->b = 31;
    if (p->b != 31) fails += 16;

    /* signed bit-fields keep their sign through the literal, at file
       scope (the static image) and at block scope alike */
    if (gt.a != 3 || gt.b != -1) fails += 32;
    struct t v = (struct t){.a = 3, .b = -1};
    if (v.a != 3 || v.b != -1) fails += 64;
    if ((struct t){.a = 3, .b = -1}.b != -1) fails += 128;
    (struct t){.a = 3, .b = -1}.b = -2;
    struct t *tp = &(struct t){.a = 1, .b = -3};
    if (tp->b != -3) fails += 256;

    return fails == 0 ? 0 : 1;
}
