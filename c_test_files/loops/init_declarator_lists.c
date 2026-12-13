int main(void) {
    int i = 20, total = 0;
    for (int i = 0, j = 3, *p = &j, a[2]; i < j; ++i) {
        a[0] = i;
        total += a[0] + *p;
    }
    return total + i - 32;
}
