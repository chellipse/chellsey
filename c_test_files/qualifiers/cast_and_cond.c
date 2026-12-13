/* Casts may drop qualifiers; comparisons and the conditional operator
   combine them. The const object itself is never written through the cast. */
int main(void) {
    const int x = 2;
    int y = 3;
    const int *p = &x;
    int *q = &y;
    const int *r = (1 ? p : q);
    int *s = (int *)r;
    return (p == q) + *s + (int)x + sizeof(const int *) + sizeof(x);
}
