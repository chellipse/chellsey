/* Volatile pointees and volatile objects stay writable; stepping a
   pointer to const elements is fine (the pointer object is not const). */
int main(void) {
    int x = 1;
    int a[2];
    a[1] = 6;
    volatile int *p = &x;
    *p = 4;
    const int *q = a;
    q++;
    return x + *q;
}
