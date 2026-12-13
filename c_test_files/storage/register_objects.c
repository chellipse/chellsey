/* A `register` object's value is usable normally — loads, stores, updates —
   only its address is off limits (errors/storage_class.c), and a `register`
   array may still be sized, since `sizeof` never decays it (6.3.2.1p3). */
int bump(register int x) {
    x += 2;
    x++;
    return x;
}

int main(void) {
    register int x = 40;
    int y = 1;
    register int *p = &y;
    register int a[3];
    *p = bump(x); /* 43 */
    return *p + (int)sizeof a + (int)sizeof x; /* 43 + 12 + 4 = 59 */
}
