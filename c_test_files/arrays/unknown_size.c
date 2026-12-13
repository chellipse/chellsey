/* An array of unknown size, `int[]`, is an incomplete type: it can't be an
   object or be stepped over, but a pointer to it is compatible with a
   pointer to an array of any length of `int`. Such pointers assign and
   compare across lengths, a conditional over them takes their composite
   type (the known length), and redeclarations combine the same way. */
int sum(int (*row)[], int n);
int sum(int (*row)[4], int n);

int sum(int (*row)[], int n) {
    int s = 0;
    for (int i = 0; i < n; i++) {
        s += (*row)[i];
    }
    return s;
}

int main(void) {
    int a[4];
    a[0] = 1;
    a[1] = 2;
    a[2] = 3;
    a[3] = 4;
    int (*p)[] = &a;
    int (*q)[4] = p;
    if (p != &a || q != p) return 1;
    int (*r)[4] = 1 ? q : p;
    (*p)[0] = 10;
    return sum(&a, 4) + (*r)[0] + (*q)[3];
}
