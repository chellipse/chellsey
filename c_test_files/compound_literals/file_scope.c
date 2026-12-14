/* Outside a function body a compound literal has static storage
   duration (N3220 6.5.2.5p6): its address is an address constant usable
   in file-scope initializers, and writes through it persist. */
struct s {
    int a;
    int b;
};

int *p = (int[]){1, 2};
int *q = (int[]){1, 2};
struct s *r = &(struct s){3};
char *str = (char[]){"hi"};
int scalar = (int){5};
struct s whole = (struct s){1, 2};
struct s elems[1] = {(struct s){9}};
int vals[] = {(int){3}, 4};
int *ptrs[1] = {(int[]){7, 8}};

int main(void) {
    int fails = 0;

    if (p[0] != 1 || p[1] != 2) fails += 1;
    if (p == q) fails += 2;
    if (r->a != 3 || r->b != 0) fails += 4;
    if (str[0] != 'h' || str[1] != 'i' || str[2] != 0) fails += 8;

    p[0] = 42;
    if (p[0] != 42 || q[0] != 1) fails += 16;
    r->a = 9;
    if (r->a != 9) fails += 32;

    /* a literal of the object's own type initializes it directly */
    if (scalar != 5) fails += 64;
    if (whole.a != 1 || whole.b != 2) fails += 128;
    if (elems[0].a != 9) fails += 256;
    if (vals[0] != 3 || vals[1] != 4) fails += 512;
    if (ptrs[0][0] != 7 || ptrs[0][1] != 8) fails += 1024;

    return fails == 0 ? 0 : 1;
}
