/* Compound literals of structure and union type (N3220 6.5.2.5): the
   literal is a modifiable lvalue, usable as a value in assignment,
   return, and arguments, with designators and nested braces. */
struct s {
    int a;
    long b;
    int c[2];
};

union u {
    int i;
    long l;
};

struct s make(int x, long y) {
    return (struct s){x, y, {3, 4}};
}

int sum_a(struct s v) {
    return v.a + v.c[0] + v.c[1];
}

int main(void) {
    int fails = 0;

    struct s v = (struct s){.b = 7, .a = 3, .c = {1, 2}};
    if (v.a != 3 || v.b != 7 || v.c[0] != 1 || v.c[1] != 2) fails += 1;
    if ((struct s){1, 2, {5, 6}}.c[1] != 6) fails += 2;
    if ((struct s){9}.a != 9) fails += 4;

    (struct s){1, 2}.a = 41;
    int x = ((struct s){1, 2} = (struct s){7, 8}).b;
    if (x != 8) fails += 8;

    struct s *p = &(struct s){10, 20};
    p->a = 11;
    if (p->a != 11 || p->b != 20) fails += 16;
    if (&(struct s){1}.a != &(struct s){1}.a) {
        /* distinct occurrences are distinct objects */
    } else {
        fails += 32;
    }

    if (make(10, 20).b != 20) fails += 64;
    if (sum_a((struct s){1, 0, {2, 3}}) != 6) fails += 128;
    if (sum_a(make(4, 0)) != 11) fails += 256;

    union u w = (union u){.l = 3};
    if (w.i != 3) fails += 512;
    (union u){.i = 9}.i = 10;

    struct s nested = (struct s){
        .a = 1,
        .c = {[1] = 5},
    };
    if (nested.c[0] != 0 || nested.c[1] != 5) fails += 1024;
    if (sizeof (struct s){1, 2}.b != sizeof(long)) fails += 2048;
    if (sizeof (struct s){1, 2}.c != 2 * sizeof(int)) fails += 4096;

    return fails == 0 ? 0 : 1;
}
