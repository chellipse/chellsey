/* Assignment, initialization, argument passing, and return may add
   qualifiers to the pointee (6.5.16.1p2). */
int read(const int *p) { return *p; }
const int *pass(const int *p) { return p; }
int main(void) {
    int x = 1;
    const int *p = &x;
    int *q = &x;
    const int *r;
    r = q;
    return read(&x) + *pass(p) + *r;
}
