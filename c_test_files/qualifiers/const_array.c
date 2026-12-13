/* A const array decays to a pointer to const elements; a pointer to a
   const array may be formed the same way. Nothing writes the elements. */
int main(void) {
    int a[3];
    a[0] = 7;
    const int *p = a;
    const int (*q)[3] = &a;
    return p[0] + (*q)[0];
}
