/* Pointers across calls, at depth: a pointer-to-pointer-to-pointer out
   parameter, a pointer passed in a stack slot (7th argument), a pointer
   round-tripped through an integer parameter and back, a null pointer in
   a stack slot, and recursive traversal by pointer arithmetic. */
void set_pp(int ***ppp, int v) { ***ppp = v; }

long via7(int a, int b, int c, int d, int e, int f, int **out) {
    *out = out[0];
    return (long)a + b + c + d + e + f + **out;
}

int deref_long(long a) {
    int *p = (int *)a;
    return *p;
}

long check_null7(int a, int b, int c, int d, int e, int f, int *p) {
    return (p == 0) ? a + b + c + d + e + f : 999;
}

int sum_ptr(int *p, int n) {
    if (n == 0) return 0;
    return *p + sum_ptr(p + 1, n - 1);
}

int main(void) {
    int x = 1;
    int *p = &x;
    int **pp = &p;
    int ***ppp = &pp;
    set_pp(ppp, 70);
    if (x != 70) return 1;

    int y = 5;
    int *py = &y;
    if (via7(1, 2, 3, 4, 5, 6, &py) != 26) return 2;

    int z = 42;
    if (deref_long((long)&z) != 42) return 3;

    int *np = 0;
    if (check_null7(1, 2, 3, 4, 5, 6, np) != 21) return 4;
    if (check_null7(1, 2, 3, 4, 5, 6, &z) != 999) return 5;

    int arr[500];
    for (int i = 0; i < 500; i++)
        arr[i] = i % 10;
    if (sum_ptr(arr, 500) != 2250) return 6;

    return 42;
}
