/* Recursion through a function declared with multiple compatible prototypes
   before its definition: all declarations and recursive calls denote one
   function entity whose type is the composite (6.2.7p4). */
int sum_arr(int (*p)[], int n);
int sum_arr(int (*p)[4], int n);

int main(void) {
    int a[4];
    a[0] = 3;
    a[1] = 5;
    a[2] = 7;
    a[3] = 11;
    return sum_arr(&a, 4); /* 26 */
}

int sum_arr(int (*p)[4], int n) {
    if (n <= 0) return 0;
    return (*p)[n - 1] + sum_arr(p, n - 1);
}
